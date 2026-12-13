#!/usr/bin/env bash
set -euo pipefail

readonly SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
readonly REPOSITORY_DIR="$(cd -- "$SCRIPT_DIR/../.." && pwd)"

usage() {
  cat <<'EOF'
Usage: prepare-tag.sh

Creates an annotated, local-only release tag for the current synchronized main
commit. This command never pushes a tag.
EOF
}

fail() { echo "Error: $*" >&2; exit 1; }

package_version() {
  awk '
    /^\[package\]$/ { in_package=1; next }
    in_package && /^\[/ { exit }
    in_package && /^version = / { gsub(/"/, "", $3); print $3; exit }
  ' Cargo.toml
}

cd "$REPOSITORY_DIR"
case "${1:-}" in
  --help|-h|help) usage; exit 0 ;;
  "") ;;
  *) usage; exit 2 ;;
esac

[[ "$(git branch --show-current)" == "main" ]] || fail "this command must run on branch main"
[[ -z "$(git status --porcelain)" ]] || fail "the working tree must be clean"
git fetch origin main --tags
[[ "$(git rev-parse HEAD)" == "$(git rev-parse origin/main)" ]] || fail "branch main is not synchronized with origin/main"
version="$(package_version)"
[[ "$version" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$ ]] || fail "Cargo version is not valid SemVer"
[[ "$version" != *-SNAPSHOT ]] || fail "a SNAPSHOT version cannot be tagged"
tag="v$version"
! git show-ref --verify --quiet "refs/tags/$tag" || fail "tag $tag already exists locally"
! git ls-remote --exit-code --tags origin "refs/tags/$tag" >/dev/null 2>&1 || fail "tag $tag already exists on origin"
cargo check --workspace --locked
git tag -a "$tag" -m "Release $tag"
echo "Created $tag at $(git rev-parse HEAD)"
echo "Publish it with: git push origin $tag"
