#!/usr/bin/env bash
set -euo pipefail

readonly SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
readonly SOURCE_DIR="$(cd -- "$SCRIPT_DIR/../.." && pwd)"
temporary="$(mktemp -d)"
trap 'rm -rf "$temporary"' EXIT

origin="$temporary/origin.git"
worktree="$temporary/worktree"
git init --bare "$origin" >/dev/null
git clone "$origin" "$worktree" >/dev/null
git -C "$worktree" config user.name "Release script test"
git -C "$worktree" config user.email "release-test@example.test"
mkdir -p "$worktree/scripts/release" "$worktree/scripts" "$temporary/bin"
cp "$SOURCE_DIR/scripts/release/version.sh" "$SOURCE_DIR/scripts/release/prepare-tag.sh" "$worktree/scripts/release/"
printf '%s\n' '#!/usr/bin/env bash' 'exit 0' > "$worktree/scripts/check-quality.sh"
cat > "$temporary/bin/cargo" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail

[[ "${CARGO_FAIL:-}" != 1 ]]

if [[ " $* " != *" --locked "* && "${CARGO_SKIP_LOCK_SYNC:-}" != 1 ]]; then
  version="$(awk -F'"' '/^version = / { print $2; exit }' Cargo.toml)"
  temporary_lock="$(mktemp Cargo.lock.test.XXXXXX)"
  awk -v version="$version" '
    /^\[\[package\]\]$/ { in_package=1 }
    in_package && /^name = "release-script-fixture"$/ { root_package=1 }
    root_package && /^version = / { print "version = \"" version "\""; root_package=0; next }
    { print }
  ' Cargo.lock > "$temporary_lock"
  mv "$temporary_lock" Cargo.lock
fi
EOF
chmod +x "$worktree/scripts/release/"*.sh "$worktree/scripts/check-quality.sh" "$temporary/bin/cargo"
printf '%s\n' '[workspace]' 'members = ["."]' '' '[package]' 'name = "release-script-fixture"' 'version = "0.1.0-alpha.2-SNAPSHOT"' 'edition = "2024"' > "$worktree/Cargo.toml"
printf '%s\n' 'version = 4' '' '[[package]]' 'name = "release-script-fixture"' 'version = "0.1.0-alpha.2-SNAPSHOT"' > "$worktree/Cargo.lock"
git -C "$worktree" add .
git -C "$worktree" commit -m fixture >/dev/null
git -C "$worktree" branch -M main
git -C "$worktree" push origin main >/dev/null
git -C "$worktree" switch -c dev >/dev/null
git -C "$worktree" push --set-upstream origin dev >/dev/null

run() { PATH="$temporary/bin:$PATH" "$@"; }
expect_failure() {
  if run "$@" >/dev/null 2>&1; then
    echo "Expected failure: $*" >&2
    exit 1
  fi
}

expect_failure bash "$worktree/scripts/release/prepare-tag.sh"
run git -C "$worktree" switch dev >/dev/null
printf '%s\n' '# dirty' >> "$worktree/Cargo.toml"
expect_failure bash "$worktree/scripts/release/version.sh" prepare-release
git -C "$worktree" restore Cargo.toml
expect_failure env CARGO_FAIL=1 bash "$worktree/scripts/release/version.sh" prepare-release
test "$(awk -F'"' '/^version = / { print $2; exit }' "$worktree/Cargo.toml")" = "0.1.0-alpha.2-SNAPSHOT"
test -z "$(git -C "$worktree" status --porcelain)"
expect_failure env CARGO_SKIP_LOCK_SYNC=1 bash "$worktree/scripts/release/version.sh" prepare-release
test "$(awk -F'"' '/^version = / { print $2; exit }' "$worktree/Cargo.toml")" = "0.1.0-alpha.2-SNAPSHOT"
test "$(awk -F'"' '/name = "release-script-fixture"/{root=1; next} root && /^version = / { print $2; exit }' "$worktree/Cargo.lock")" = "0.1.0-alpha.2-SNAPSHOT"
test -z "$(git -C "$worktree" status --porcelain)"
run bash "$worktree/scripts/release/version.sh" prepare-release
test "$(git -C "$worktree" log -1 --pretty=%s)" = "chore(release): prepare v0.1.0-alpha.2"
test "$(awk -F'"' '/^version = / { print $2; exit }' "$worktree/Cargo.toml")" = "0.1.0-alpha.2"
test "$(awk -F'"' '/name = "release-script-fixture"/{root=1; next} root && /^version = / { print $2; exit }' "$worktree/Cargo.lock")" = "0.1.0-alpha.2"
git -C "$worktree" switch main >/dev/null
git -C "$worktree" merge --ff-only dev >/dev/null
git -C "$worktree" push origin main >/dev/null
run bash "$worktree/scripts/release/prepare-tag.sh"
test "$(git -C "$worktree" tag --points-at HEAD)" = "v0.1.0-alpha.2"
git -C "$worktree" push origin v0.1.0-alpha.2 >/dev/null
git -C "$worktree" switch dev >/dev/null
git -C "$worktree" merge --ff-only main >/dev/null
git -C "$worktree" push origin dev >/dev/null
expect_failure bash "$worktree/scripts/release/version.sh" next-development 0.1.0-alpha.2
expect_failure bash "$worktree/scripts/release/version.sh" next-development 0.1.0-alpha.3-SNAPSHOT
run bash "$worktree/scripts/release/version.sh" next-development 0.1.0-alpha.3
test "$(git -C "$worktree" log -1 --pretty=%s)" = "chore(version): prepare 0.1.0-alpha.3-SNAPSHOT"
test "$(awk -F'"' '/^version = / { print $2; exit }' "$worktree/Cargo.toml")" = "0.1.0-alpha.3-SNAPSHOT"
test "$(awk -F'"' '/name = "release-script-fixture"/{root=1; next} root && /^version = / { print $2; exit }' "$worktree/Cargo.lock")" = "0.1.0-alpha.3-SNAPSHOT"
echo "Release scripts: all temporary-repository scenarios passed."
