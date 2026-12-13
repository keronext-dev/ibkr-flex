#!/usr/bin/env bash
set -euo pipefail

readonly SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
readonly REPOSITORY_DIR="$(cd -- "$SCRIPT_DIR/../.." && pwd)"
readonly SNAPSHOT_SUFFIX="-SNAPSHOT"

usage() {
  cat <<'EOF'
Usage:
  version.sh prepare-release
  version.sh next-development VERSION

Prepare a release from a -SNAPSHOT version, or start the explicitly named next
development cycle. This command never pushes commits or tags.
EOF
}

fail() { echo "Error: $*" >&2; exit 1; }

require_clean_dev() {
  [[ "$(git branch --show-current)" == "dev" ]] || fail "this command must run on branch dev"
  [[ -z "$(git status --porcelain)" ]] || fail "the working tree must be clean"
  git fetch origin dev main --tags
  [[ "$(git rev-parse HEAD)" == "$(git rev-parse origin/dev)" ]] || fail "branch dev is not synchronized with origin/dev"
}

package_version() {
  awk '
    /^\[package\]$/ { in_package=1; next }
    in_package && /^\[/ { exit }
    in_package && /^version = / { gsub(/"/, "", $3); print $3; exit }
  ' Cargo.toml
}

package_lock_version() {
  local package_name
  package_name="$(awk '
    /^\[package\]$/ { in_package=1; next }
    in_package && /^\[/ { exit }
    in_package && /^name = / { gsub(/"/, "", $3); print $3; exit }
  ' Cargo.toml)"

  awk -v package_name="$package_name" '
    /^\[\[package\]\]$/ { in_package=1; name=""; next }
    in_package && /^name = / { gsub(/"/, "", $3); name=$3; next }
    in_package && name == package_name && /^version = / {
      gsub(/"/, "", $3); print $3; exit
    }
  ' Cargo.lock
}

valid_semver() {
  [[ "$1" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$ ]]
}

tag_is_unused() {
  local tag="$1"
  ! git show-ref --verify --quiet "refs/tags/$tag" || fail "tag $tag already exists locally"
  ! git ls-remote --exit-code --tags origin "refs/tags/$tag" >/dev/null 2>&1 || fail "tag $tag already exists on origin"
}

replace_version() {
  local version="$1" temporary
  temporary="$(mktemp Cargo.toml.release.XXXXXX)"
  awk -v version="$version" '
    /^\[package\]$/ { in_package=1 }
    in_package && /^version = / { print "version = \"" version "\""; next }
    { print }
  ' Cargo.toml > "$temporary"
  mv "$temporary" Cargo.toml
}

verify_cargo() {
  cargo check --workspace
  local manifest_version lock_version
  manifest_version="$(package_version)"
  lock_version="$(package_lock_version)"
  [[ "$lock_version" == "$manifest_version" ]] || fail "Cargo.lock records $lock_version for the root package, expected $manifest_version"
  cargo check --workspace --locked
}

restore_on_failure() {
  local exit_code="$?"
  if [[ "$exit_code" -ne 0 && -n "${BACKUP_DIR:-}" ]]; then
    cp "$BACKUP_DIR/Cargo.toml" Cargo.toml
    cp "$BACKUP_DIR/Cargo.lock" Cargo.lock
  fi
  exit "$exit_code"
}

prepare_release() {
  require_clean_dev
  local current tag release_version
  current="$(package_version)"
  [[ "$current" == *"$SNAPSHOT_SUFFIX" ]] || fail "the current version must end in $SNAPSHOT_SUFFIX"
  release_version="${current%$SNAPSHOT_SUFFIX}"
  valid_semver "$release_version" || fail "the current version is not valid SemVer"
  tag="v$release_version"
  tag_is_unused "$tag"

  BACKUP_DIR="$(mktemp -d)"
  cp Cargo.toml Cargo.lock "$BACKUP_DIR/"
  trap restore_on_failure EXIT
  replace_version "$release_version"
  verify_cargo
  ./scripts/check-quality.sh
  git add Cargo.toml Cargo.lock
  git commit -m "chore(release): prepare $tag"
  trap - EXIT
  rm -rf "$BACKUP_DIR"
  echo "Prepared $tag. Create and merge the dev-to-main pull request before tagging."
}

semver_greater_than() {
  local candidate="$1" published="$2"
  [[ "$candidate" != "$published" ]] || return 1
  candidate="${candidate%%+*}"
  published="${published%%+*}"
  local candidate_core="${candidate%%-*}" published_core="${published%%-*}"
  local c_major c_minor c_patch p_major p_minor p_patch
  IFS=. read -r c_major c_minor c_patch <<< "$candidate_core"
  IFS=. read -r p_major p_minor p_patch <<< "$published_core"
  for part in major minor patch; do
    local c_value="c_$part" p_value="p_$part"
    (( ${!c_value} > ${!p_value} )) && return 0
    (( ${!c_value} < ${!p_value} )) && return 1
  done
  local c_pre="" p_pre=""
  [[ "$candidate" == *-* ]] && c_pre="${candidate#*-}"
  [[ "$published" == *-* ]] && p_pre="${published#*-}"
  [[ -z "$c_pre" && -n "$p_pre" ]] && return 0
  [[ -n "$c_pre" && -z "$p_pre" ]] && return 1
  local c_parts p_parts index=0 c_part p_part
  IFS=. read -r -a c_parts <<< "$c_pre"
  IFS=. read -r -a p_parts <<< "$p_pre"
  while (( index < ${#c_parts[@]} || index < ${#p_parts[@]} )); do
    [[ "$index" -ge "${#c_parts[@]}" ]] && return 1
    [[ "$index" -ge "${#p_parts[@]}" ]] && return 0
    c_part="${c_parts[$index]}"; p_part="${p_parts[$index]}"
    if [[ "$c_part" != "$p_part" ]]; then
      [[ "$c_part" =~ ^[0-9]+$ && "$p_part" =~ ^[0-9]+$ ]] && (( 10#$c_part > 10#$p_part )) && return 0
      [[ "$c_part" =~ ^[0-9]+$ && "$p_part" =~ ^[0-9]+$ ]] && return 1
      [[ "$c_part" =~ ^[0-9]+$ ]] && return 1
      [[ "$p_part" =~ ^[0-9]+$ ]] && return 0
      [[ "$c_part" > "$p_part" ]] && return 0 || return 1
    fi
    ((index += 1))
  done
  return 1
}

next_development() {
  local next_version="${1:-}"
  [[ -n "$next_version" ]] || fail "next-development requires a version"
  [[ "$next_version" != *"$SNAPSHOT_SUFFIX" ]] || fail "provide the version without $SNAPSHOT_SUFFIX"
  valid_semver "$next_version" || fail "the next version is not valid SemVer"
  require_clean_dev
  git merge-base --is-ancestor origin/main HEAD || fail "origin/main has not been integrated into dev"
  local published="$(package_version)"
  [[ "$published" != *"$SNAPSHOT_SUFFIX" ]] || fail "the current version must be a published, non-SNAPSHOT version"
  valid_semver "$published" || fail "the current version is not valid SemVer"
  git ls-remote --exit-code --tags origin "refs/tags/v$published" >/dev/null 2>&1 || fail "tag v$published does not exist on origin"
  semver_greater_than "$next_version" "$published" || fail "the next version must be strictly greater than $published"

  BACKUP_DIR="$(mktemp -d)"
  cp Cargo.toml Cargo.lock "$BACKUP_DIR/"
  trap restore_on_failure EXIT
  replace_version "$next_version$SNAPSHOT_SUFFIX"
  verify_cargo
  git add Cargo.toml Cargo.lock
  git commit -m "chore(version): prepare $next_version$SNAPSHOT_SUFFIX"
  trap - EXIT
  rm -rf "$BACKUP_DIR"
  echo "Prepared $next_version$SNAPSHOT_SUFFIX. Push dev when ready."
}

cd "$REPOSITORY_DIR"
case "${1:-}" in
  prepare-release) [[ "$#" -eq 1 ]] || { usage; exit 2; }; prepare_release ;;
  next-development) [[ "$#" -eq 2 ]] || { usage; exit 2; }; next_development "$2" ;;
  --help|-h|help) usage ;;
  *) usage; exit 2 ;;
esac
