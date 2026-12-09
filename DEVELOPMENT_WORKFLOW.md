# Workflow de développement et Pull Requests

## Règle de travail

`main` est la branche stable, compilable et distribuable. Tout changement part
d'une branche courte nommée `feature/*`, `fix/*` ou `chore/*`. Ouvrir une Draft
Pull Request dès que le travail doit être visible ; la passer en *Ready for
review* seulement lorsque les contrôles requis sont verts.

Avant un push significatif, exécuter :

```sh
cargo install --locked cargo-deny --version 0.22.3
./scripts/check-quality.sh
./scripts/check-security-and-licenses.sh
```

Après succès des contrôles et de la PR, intégrer exclusivement par *Squash and
merge*, puis supprimer la branche distante. Ne pas pousser directement sur
`main`, ne pas créer de tag de release depuis une PR.

## Workflows

- `ci.yml` : formatage, Clippy, tests, advisories RustSec et politique de
  licences ;
- `build.yml` : compilation release et smoke tests Linux x86_64, Windows
  x86_64 et macOS ARM64, y compris une matrice nocturne à 02:30 UTC si `main`
  a changé depuis la dernière exécution réussie ;
- `release.yml` : packaging et publication uniquement sur un tag `v*` dont le
  commit est atteignable depuis `main`.

Les workflows de PR et de `main` annulent leur exécution devenue obsolète
lorsqu'un commit plus récent arrive. Les branches de travail ne déclenchent pas
de workflow `push` en plus de leur PR. Les workflows de PR utilisent
`pull_request`, jamais `pull_request_target`, n'emploient aucun secret et ont
seulement la permission `contents: read`.

## Configuration GitHub manuelle

Après avoir créé ou défini `main` comme branche par défaut, configurer une règle
de protection ou un ruleset pour `main` :

1. exiger une Pull Request avant fusion, sans exigence d'approbateur tant que
   le projet est maintenu par une seule personne ;
2. exiger les checks `CI / Quality and tests`,
   `CI / Security and licence policy`, et les trois checks `Build / …` ;
3. bloquer les force-pushes et la suppression de la branche ;
4. exiger un historique linéaire et n'autoriser que *Squash merging* dans les
   réglages généraux du dépôt ;
5. activer la suppression automatique des branches de PR fusionnées.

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
