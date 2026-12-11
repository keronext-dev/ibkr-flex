# Hooks Git locaux

Les hooks sont une barrière locale rapide ; ils complètent la CI et ne s’y
substituent pas. Ils n’effectuent ni build, ni tests unitaires, ni accès réseau.

## Installation

Prérequis : Git, Gitleaks et, dans un dépôt contenant du Rust, Cargo/Rustfmt.

Sous Linux, macOS ou Windows avec Git Bash :

```sh
./scripts/install-hooks.sh
```

Le script refuse d’écraser une valeur existante de `core.hooksPath` ou un hook
historique `.git/hooks/pre-commit`. Il est idempotent lorsque la configuration
Keronext est déjà active. Il configure uniquement le dépôt courant :

```sh
git config --local core.hooksPath .githooks
```

Pour retirer cette configuration sans modifier un éventuel autre mécanisme de
hooks :

```sh
./scripts/uninstall-hooks.sh
```

## Contrôles au commit

Le hook `.githooks/pre-commit` contrôle l’index Git, c’est-à-dire exactement
le contenu qui sera committé, y compris lorsqu’un fichier est partiellement
indexé.

- si un fichier `.rs` est indexé, il archive l’index dans un répertoire
  temporaire et exécute `cargo fmt --all -- --check` sur cette archive ;
- il exécute `gitleaks git --staged --redact --no-banner` avec les règles
  natives de Gitleaks. Aucun fichier de configuration Gitleaks spécifique
  n’existe actuellement dans ce dépôt.

Un outil absent ou un contrôle en échec bloque le commit et affiche la commande
de remédiation. Le hook ne modifie ni fichiers ni index et n’installe aucune
dépendance.

Avant une PR, exécuter aussi les contrôles DevSecOps documentés par le dépôt.
Ne jamais utiliser `git commit --no-verify` sans autorisation explicite.

