# ibkr-flex — remaining work

## CI/CD et release

- [x] Ajouter une CI GitHub Actions : formatage, Clippy, tests et smoke tests
  sur Linux x86_64, Windows x86_64 et macOS ARM64 pour les pull requests et
  les déclenchements manuels ; les pushes de branche gardent le contrôle Linux
  rapide.
- [x] Ajouter une release en deux temps : le tag ou une exécution manuelle
  reconstruit strictement le commit tagué, valide et archive les binaires ; la
  publication GitHub n'intervient qu'après succès de toute la matrice P0, avec
  checksums SHA-256. Une release existante doit être un brouillon ; aucun asset
  n'est écrasé silencieusement.
- [ ] Ajouter l'audit des dépendances, SBOM, attestations de provenance et
  signatures des binaires.
- [x] Exécuter un test d'intégration du véritable binaire sur chaque runner :
  `--help`, `--version`, import/list/export atomique du Store chiffré, chemins
  avec espaces et Unicode, et absence de token Flex dans les sorties et CSV
  exportés. Le format KDBX interopérable reste un travail distinct : le Store
  actuellement testé est le format chiffré transitoire.
- [ ] Isoler le transport Flex derrière un port afin d'ajouter un serveur HTTP
  simulé aux tests du binaire (succès, timeout, erreur et retry), sans compte
  ni token IBKR réel.
- [ ] Qualifier une solution PTY réellement multiplateforme pour le menu
  interactif ; couvrir navigation, annulation et saisie masquée avant de
  déclarer cette couche automatisée sur Windows et macOS.

## Configuration locale

- [x] Do not load a `.env` file implicitly. Interactive use keeps Flex tokens
  in the local encrypted vault; automation receives variables explicitly from
  its execution environment. Both interactive and direct downloads accept a
  configurable `--root` archive directory.

## Download workflow

- [x] Add functional menu tests for selection, archive-root handling and
  recovery after an IBKR error. The menu retains failures while subsequent
  reports run.
- [x] Print a final download summary: downloaded, already present, and failed.
  A failed report no longer prevents the remaining selected reports from being
  attempted.
- [x] Retry other documented temporary IBKR errors in addition to throttling
  error `1018`, without retrying invalid credentials or invalid queries. The
  transient Flex V3 codes `1001`, `1004`–`1009`, `1019` and `1021` wait five
  seconds; `1018` preserves its 60-second backoff.
- [x] Let the interactive menu select a period instead of only the last
  complete calendar month. It offers the last complete month, a month, or an
  inclusive custom period bounded to the Flex 365-day maximum.
- [x] Validate all nine supported Flex Query types against downloaded IBKR
  reports (`2026-11`). Empty `interest_accruals`, `lent` and `options_paid`
  reports are accepted with the expected warning.

## Configuration CSV et Store local

- [x] Import and export the Excel-compatible configuration CSV. Import is
  previewed and uses an explicit `merge` or `replace` strategy; export never
  contains Flex tokens. The Store applies the prepared snapshot atomically.
- [x] Use Store configurations for the interactive menu, `list flex`, and
  `fetch --uuid`; individual portfolio TOML files are no longer read at
  runtime. `config complete-tokens` prompts portfolio by portfolio for missing
  tokens.
- [x] Delete the legacy TOML profile parser and legacy vault association
  implementation. Collection configuration is exclusively CSV/Store based.
