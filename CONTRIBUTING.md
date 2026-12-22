# Contributing

Changes should preserve the boundary between transport framing, login packets,
game packets, and session orchestration. Put a new action's byte layout in
`eq-network-game` and expose it through a typed high-level command or method.
Keep application policy, storage, user-interface behavior, and server-specific
credentials outside this workspace.

Public APIs require rustdoc that explains their purpose and, where applicable,
their errors, panics, and safety requirements. Prefer domain structs and enums
over unlabelled tuples, booleans, or raw opcodes. Mark public data types
`#[non_exhaustive]` when compatible variants or fields may be added. Preserve
unknown wire values when doing so helps diagnostics or forward compatibility.

Tests must use synthetic packet data, with one exception: the replay clips
under `crates/eq-network-replay/clips/`, a few packets each, cut from a
capture with its `eq-clip` tool, which scrubs names, chat and addresses (see
that crate's README). Never commit whole packet captures, live logs, login
sessions, account names, passwords, tokens, or environment files.

The automatic [PR checks](.github/workflows/lint.yml) verify formatting and
dependency policy on Windows. To run the full checks locally on Windows with
the default CI toolchain, use PowerShell.

```powershell
cargo +1.99.0 fmt --all -- --check
cargo +1.99.0 clippy --workspace --all-targets --all-features -- -D warnings
cargo +1.99.0 clippy --workspace --all-targets -- -D warnings
cargo +1.99.0 test --workspace --all-targets
cargo +1.99.0 test --workspace --all-targets --all-features
cargo +1.99.0 test --workspace --doc --all-features
$env:CUSTOM_LIBFUZZER_PATH = './libfuzzer.a'
cargo +1.99.0 check --manifest-path fuzz/Cargo.toml
Remove-Item Env:CUSTOM_LIBFUZZER_PATH  # or `cargo fuzz` can't link
$env:RUSTDOCFLAGS = '-D warnings'
cargo +1.99.0 doc --workspace --all-features --no-deps
cargo +1.99.0 doc --workspace --no-deps
```

`contrib/check.ps1` runs the same rustfmt, Clippy and rustdoc commands and
stops at the first failure; add `-Test` for the tests, the doctests and the
compile check of the fuzz targets. That check links nothing, so it names a
libFuzzer that need not exist, which keeps the C++ one from being built. Its
last line names the HEAD and index tree it checked. Run it before handing off
a change, and install its pre-push hook once per clone so that a push runs it
first (`git push --no-verify` skips it once):

```powershell
git config core.hooksPath .githooks
pwsh -NoProfile -File contrib/check.ps1
```

The manual [CI workflow](.github/workflows/ci.yml) runs the same Clippy,
tests, fuzz compile check and rustdoc on one selected platform. Windows and
Rust 1.99.0 are the defaults. Select Linux explicitly for a Linux check.

Record a change's changelog entry as a new file in `changelog.d/`, not as an
edit to `CHANGELOG.md`, so that pull requests never conflict over the
changelog; [changelog.d/README.md](changelog.d/README.md) has the details.
Maintainers fold the fragments in with `python3 contrib/fold-changelog.py`.

Every unsafe block is forbidden at the workspace lint level. Dependencies must
pass `cargo deny check` for advisories, acceptable licenses, duplicate-version
policy, and approved registries.
