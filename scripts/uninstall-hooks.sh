#!/usr/bin/env bash
set -euo pipefail

repo_root="$(git rev-parse --show-toplevel 2>/dev/null)" || {
  echo "uninstall-hooks: ce script doit être exécuté depuis un dépôt Git." >&2
  exit 1
}
cd "$repo_root"

configured_path="$(git config --local --get core.hooksPath || true)"
if [[ -z "$configured_path" ]]; then
  echo "Hooks Git Keronext déjà désactivés."
  exit 0
fi

if [[ "$configured_path" != ".githooks" ]]; then
  echo "uninstall-hooks: core.hooksPath pointe vers '$configured_path'." >&2
  echo "Aucune configuration existante n’a été modifiée." >&2
  exit 1
fi

git config --local --unset core.hooksPath
echo "Hooks Git Keronext désactivés."

