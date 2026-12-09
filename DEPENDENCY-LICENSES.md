# Dependency license inventory

This inventory is a qualification snapshot, not legal advice. The blocking
source of truth is [`deny.toml`](deny.toml), enforced by `cargo-deny`.

## Qualification snapshot — 2026-12-09

Command used with `cargo-deny 0.22.3`:

```sh
cargo deny --locked --all-features \
  --target x86_64-unknown-linux-gnu \
  --target x86_64-pc-windows-msvc \
  --target aarch64-apple-darwin \
  check licenses
```

The resolved workspace graph has 187 packages. The detected SPDX identifiers
are `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `BSL-1.0`,
`CDLA-Permissive-2.0`, `ISC`, `MIT`, `Unicode-3.0`, and `Unlicense`.

`BSL-1.0` and `Unlicense` only occur in expressions that also offer an
authorized licence, so they satisfy the policy. No GPL, AGPL, or LGPL licence
was detected.

## Targeted CDLA exception

`webpki-roots 1.0.9` is used through `reqwest 0.12.28` and declares only
`CDLA-Permissive-2.0`. It distributes CA root certificate data. Keronext
approves this licence exclusively for that crate through a `cargo-deny`
per-crate exception; it is not added to the global allow-list and remains
rejected for every other dependency.

The full text is in [`THIRD_PARTY_LICENSES`](THIRD_PARTY_LICENSES), copied into
every release archive with the binary. This is a documented policy decision,
not a complete legal audit.

## Follow-up assessments

`cargo-about 0.9.3` was assessed as a candidate for generating complete
third-party notices. It would require a second pinned tool plus a project
configuration and template; this increment keeps the release workflow simple
by shipping the complete notice needed by the sole non-global exception. Revisit
automation together with the pending SBOM and provenance work.

The `webpki-roots` maintainers' recommendation to assess
`rustls-platform-verifier` for system trust-store integration is a separate TLS
security decision. It does not change the licence policy and does not block the
MVP.

## Scope and limits

The command activates all available Cargo features and evaluates the Linux,
Windows, and macOS targets distributed by this repository. `cargo-deny` does
not establish legal compliance by itself: native libraries, bundled
executables, and code provenance remain subject to separate review. KeePassXC
may be used independently for KDBX validation tests and is not incorporated in
the Keronext binaries.
