# Workflow de développement et Pull Requests

## Règle de travail

`main` est la branche stable, compilable et distribuable. `dev` est la branche
d'intégration. Tout changement part d'une branche courte nommée `feature/*` ou
`fix/*`, puis passe par une Draft Pull Request vers `dev`. La promotion de `dev`
vers `main` passe aussi par une Pull Request. Ouvrir une Draft Pull Request dès
que le travail doit être visible ; la passer en *Ready for review* seulement
lorsque les contrôles requis sont verts.

Avant un push significatif, exécuter :

```sh
cargo install --locked cargo-deny --version 0.22.3
./scripts/check-quality.sh
./scripts/check-security-and-licenses.sh
```

Les contrôles rapides au commit sont décrits dans
[`DEVELOPMENT_HOOKS.md`](DEVELOPMENT_HOOKS.md). Ils sont locaux, ne remplacent
pas la CI et ne doivent pas être contournés avec `--no-verify`.

Après succès des contrôles et de la PR, intégrer exclusivement par *Squash and
merge*, puis supprimer la branche distante. Ne pas pousser directement sur
`main`, ne pas créer de tag de release depuis une PR.

## Workflows

- `ci.yml` : formatage, Clippy, tests, advisories RustSec et politique de
  licences ;
- `build.yml` : compilation release et smoke tests Linux x86_64, Windows
  x86_64 et macOS ARM64 ; macOS est systématique pour les PR vers `main` et
  les releases, mais optionnel ailleurs afin de ne pas attendre inutilement un
  runner macOS pendant le développement ;
- `release.yml` : packaging et publication uniquement sur un tag `v*` dont le
  commit est atteignable depuis `main`.

Les workflows de PR et de `main` annulent leur exécution devenue obsolète
lorsqu'un commit plus récent arrive. Les branches de travail ne déclenchent pas
de workflow `push` en plus de leur PR. Les workflows de PR utilisent
`pull_request`, jamais `pull_request_target`, n'emploient aucun secret et ont
seulement la permission `contents: read`.

## Build macOS à la demande

Le runner macOS reste `macos-15`. La variable de configuration GitHub Actions
`ENABLE_MACOS`, si elle vaut exactement `true`, inclut macOS dans les PR vers
`dev`, les pushes vers `main` et la nightly. Si elle est absente ou a une autre
valeur, macOS est ignoré dans ces cas. Une PR vers `main` l'exécute toujours,
quelle que soit cette variable.

Créer ou modifier la variable au niveau du dépôt dans **Settings → Secrets
and variables → Actions → Variables** :

```sh
gh variable set ENABLE_MACOS --body true --repo keronext-dev/ibkr-flex
gh variable set ENABLE_MACOS --body false --repo keronext-dev/ibkr-flex
```

Dans **Actions → Build → Run workflow**, deux options sont disponibles :

- exécution standard : laisser les deux options décochées (Linux et Windows) ;
- exécution complète : cocher `include_macos` (Linux, Windows et macOS) ;
- diagnostic macOS isolé : cocher `macos_only` (macOS seul, sans Linux ni
  Windows).

Le paramètre manuel est prioritaire sur `ENABLE_MACOS` : un lancement manuel
standard n'exécute pas macOS, même si la variable est activée. Les commandes
équivalentes sont :

```sh
gh workflow run build.yml --ref feature/CI-002-configurable-macos -f include_macos=true
gh workflow run build.yml --ref feature/CI-002-configurable-macos -f macos_only=true
```

## Configuration GitHub manuelle

Configurer deux rulesets (ou protections de branche) : un commun à `dev` et
`main`, puis un complément propre à `main`.

Le ruleset commun doit :

1. exiger une Pull Request avant fusion, sans exigence d'approbateur tant que
   le projet est maintenu par une seule personne ;
2. exiger les checks `CI / Quality and tests`,
   `CI / Security and licence policy`, `Build / Linux x86_64` et
   `Build / Windows x86_64` ;
3. bloquer les force-pushes et la suppression de la branche ;
4. exiger un historique linéaire et n'autoriser que *Squash merging* dans les
   réglages généraux du dépôt ;
5. activer la suppression automatique des branches de PR fusionnées.

Le complément ciblant uniquement `main` doit en plus exiger `Build / macOS
ARM64`. Ainsi, l'absence volontaire de macOS ne bloque jamais une PR vers
`dev`, tandis qu'une PR vers `main` ne peut être fusionnée sans build macOS.
Les noms des checks restent stables.

Ces réglages GitHub, la création de `main` et le changement de branche par
défaut nécessitent une action d'administrateur ; ils ne sont pas modifiables
depuis un fichier de workflow.

## État de l'audit de sécurité

`scripts/check-security-and-licenses.sh` est volontairement bloquant. À la
qualification initiale, l'audit RustSec bloque sur des versions verrouillées de
`rustls`, `rustls-webpki`, `webpki-roots`, `tokio`, `url` et `serde_json`, et
signale `chrono` comme non maintenu. Les correctifs proposés impliquent des
mises à jour de dépendances ; ils sont donc à examiner dans un incrément dédié,
avec tests et sans ajouter d'exception d'advisory pour faire passer la CI.
