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
  x86_64 et macOS ARM64 ; macOS est optionnel afin de ne pas attendre
  inutilement un runner macOS pendant le développement ou la publication ;
- `release.yml` : packaging et publication sur un tag `v*` dont le commit est
  atteignable depuis `main`. Une relance manuelle cible explicitement un tag
  existant et compile toujours son commit, indépendamment de la branche choisie
  dans l'interface GitHub.

## Reprise d'une publication de release

Si une publication échoue après la création du tag, ne pas supprimer ni
recréer ce tag. Dans **Actions → Release → Run workflow**, sélectionner une
branche contenant le workflow corrigé (normalement `main`) et renseigner le
tag existant, par exemple `v0.1.0-alpha.2`. Le workflow vérifie l'existence du
tag, son accessibilité depuis `main` et la concordance avec la version du
paquet avant de reconstruire ce commit. Il ne peut reprendre qu'une release
absente ou encore en brouillon ; une release déjà publiée reste protégée.

Les jobs de release ne restaurent ni n'écrivent de cache Cargo : une
publication est volontairement plus lente afin de ne pas consommer un cache
accessible depuis des branches de travail. Les workflows CI et Build ne
mettent en cache que les téléchargements Cargo (`registry` et `git`), sous une
clé exacte de `Cargo.lock` ; ils n'utilisent ni `target` ni clé de restauration
générique. Le tag manuel reste une entrée non fiable pour l'analyse statique,
mais il est refusé avant toute compilation s'il n'existe pas, si son commit
n'est pas atteignable depuis `main`, ou si la version du paquet ne lui
correspond pas.

Les workflows de PR et de `main` annulent leur exécution devenue obsolète
lorsqu'un commit plus récent arrive. Les branches de travail ne déclenchent pas
de workflow `push` en plus de leur PR. Les workflows de PR utilisent
`pull_request`, jamais `pull_request_target`, n'emploient aucun secret et ont
seulement la permission `contents: read`.

## Build macOS à la demande

Le runner macOS reste `macos-15`. La variable de configuration GitHub Actions
`ENABLE_MACOS`, si elle vaut exactement `true`, inclut macOS dans les PR, les
pushes vers `main`, la nightly et les releases. Si elle est absente ou a une
autre valeur, macOS est ignoré dans ces cas.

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

Ne pas exiger `Build / macOS ARM64` dans les rulesets tant que macOS demeure
optionnel. Exécuter macOS avant une release par la variable `ENABLE_MACOS` ou
un lancement manuel complet.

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
