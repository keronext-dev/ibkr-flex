#!/usr/bin/env bash
set -euo pipefail

repo_root="$(git rev-parse --show-toplevel 2>/dev/null)" || {
  echo "install-hooks: ce script doit être exécuté depuis un dépôt Git." >&2
  exit 1
}
cd "$repo_root"

require_tool() {
  command -v "$1" >/dev/null 2>&1 || {
    echo "install-hooks: outil requis absent : $1" >&2
    exit 1
  }
}

require_tool git
require_tool gitleaks
if git ls-files --error-unmatch '*.rs' >/dev/null 2>&1; then
  require_tool cargo
fi

configured_path="$(git config --local --get core.hooksPath || true)"
if [[ -n "$configured_path" && "$configured_path" != ".githooks" ]]; then
  echo "install-hooks: core.hooksPath pointe déjà vers '$configured_path'." >&2
  echo "Aucune configuration existante n’a été remplacée." >&2
  exit 1
fi

legacy_hook="$(git rev-parse --git-path hooks/pre-commit)"
if [[ -z "$configured_path" && -e "$legacy_hook" ]]; then
  echo "install-hooks: hook préexistant détecté : $legacy_hook" >&2
  echo "Aucune configuration existante n’a été remplacée." >&2
  exit 1
fi

git config --local core.hooksPath .githooks
echo "Hooks Git activés : core.hooksPath=.githooks"
