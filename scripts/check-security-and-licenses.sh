#!/usr/bin/env bash
set -euo pipefail

readonly CARGO_DENY_VERSION="0.22.3"
readonly TARGETS=(
  "x86_64-unknown-linux-gnu"
  "x86_64-pc-windows-msvc"
  "aarch64-apple-darwin"
)

if [[ "$(cargo deny --version)" != "cargo-deny ${CARGO_DENY_VERSION}" ]]; then
  echo "cargo-deny ${CARGO_DENY_VERSION} est requis." >&2
  echo "Installation : cargo install --locked cargo-deny --version ${CARGO_DENY_VERSION}" >&2
  exit 1
fi

cd "$(dirname "${BASH_SOURCE[0]}")/.."
args=(--locked --all-features)
for target in "${TARGETS[@]}"; do
  args+=(--target "${target}")
done

cargo deny "${args[@]}" check advisories licenses
