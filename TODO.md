# ibkr-flex — remaining work

## CI/CD et release

- [x] Adopter le workflow branches courtes + Draft PR vers `main` : CI
  DevSecOps Linux et build/smoke-test multiplateforme sont séparés dans
  `ci.yml` et `build.yml`; les pushes sont limités à `main`, les exécutions
  obsolètes sont annulées et `release.yml` ne se déclenche que sur tag. Les
  scripts locaux, la stratégie Squash et les réglages manuels de protection de
  branche sont documentés dans `DEVELOPMENT_WORKFLOW.md`.
- [x] Ajouter les hooks Git versionnés communs : le pré-commit vérifie le
  formatage de l'index Rust et les secrets Gitleaks sans accès réseau, avec
  installation/désinstallation explicites et documentation dans
  `DEVELOPMENT_HOOKS.md`. Les hooks restent un complément local à la CI.
- [ ] Configurer dans GitHub la branche par défaut `main`, le ruleset de PR et
  les checks obligatoires documentés ; aucune approbation externe n'est requise
  tant que le dépôt est maintenu par une seule personne.
- [x] Ajouter un contrôle RustSec bloquant avec `cargo-deny` dans la CI et les
  releases. Qualification initiale : des avis bloquent actuellement sur
  `rustls`, `rustls-webpki`, `webpki-roots`, `tokio`, `url` et `serde_json` ;
  `chrono` est signalé non maintenu. Aucune dépendance ni exception d'advisory
  n'a été modifiée dans cet incrément.
- [x] Remplacer `dirs` par `home 0.5.11` pour la résolution portable de
  `$HOME` : `dirs-sys` introduisait `option-ext` sous MPL-2.0, refusée par la
  politique. `home` est MIT/Apache-2.0 ; aucun élargissement ni exception MPL
  n'a été ajouté. Vérifié par `cargo deny --locked --all-features` sur les
  cibles Linux, Windows et macOS.
- [ ] Traiter les advisories RustSec par une mise à jour qualifiée des
  dépendances, notamment le correctif `rustls >= 0.23.46`, sans contourner le
  contrôle bloquant.

- [x] Séparer CI et build : `ci.yml` exécute formatage, Clippy, tests et
  contrôles DevSecOps sur PR et `main`; `build.yml` compile et smoke-teste les
  plateformes sur les mêmes événements et chaque nuit à 02:30 UTC si
  `main` a changé depuis la dernière nightly réussie. macOS est configurable
  par `ENABLE_MACOS` pour les PR, les pushes, la nightly et les releases, ou
  déclenchable manuellement seul. Les pushes de
  branches de travail sont
  supprimés pour éviter les doublons avec les PR.
- [x] Ajouter une release en deux temps déclenchée par tag, relançable depuis
  l'exécution du tag existant : elle vérifie que le commit tagué est issu
  de `main`, valide et archive les binaires, puis publie seulement après succès
  de toute la matrice P0 et des checksums SHA-256. Une release existante doit
  être un brouillon ; aucun asset n'est écrasé silencieusement. La publication
  configure explicitement le dépôt GitHub CLI, sans checkout ni cache Cargo
  inutiles.
- [x] Standardiser le cycle de version manuel : scripts portables de préparation
  de release, tag local annoté et initialisation explicite du prochain
  `-SNAPSHOT`, accompagnés de `RELEASE.md`. La pipeline refuse désormais une
  version `SNAPSHOT` et rejoue formatage, Clippy et tests sur le commit tagué
  avant les builds et la publication. Les scripts synchronisent la version du
  paquet racine dans `Cargo.lock` et refusent tout commit si elle diffère de
  `Cargo.toml`; vérifié par les scénarios de scripts de release.
- [x] Run all pinned GitHub-maintained workflow actions on Node.js 24:
  checkout v7.0.1, cache v6.1.0, upload-artifact v7.0.2, and
  download-artifact v8.0.0. Every SHA is annotated with its semantic version.
- [ ] Ajouter l'audit des dépendances, SBOM, attestations de provenance et
  signatures des binaires.
  - [x] Ajouter `cargo-deny 0.22.3` pour les licences : politique restrictive,
    CI GitHub Actions et release bloquantes, sur fonctionnalités Cargo et
    cibles Linux, Windows et macOS. Qualification documentée dans
    `DEPENDENCY-LICENSES.md` ; exception ciblée documentée pour
    `webpki-roots 1.0.9` (`CDLA-Permissive-2.0`) et notice complète incluse
    dans chaque archive de release, sans autorisation globale de cette licence.
  - [x] Évaluer `cargo-about` pour générer les notices : différé à l'incrément
    SBOM/provenance afin d'éviter un second outil et ses templates dans la CI
    tant que seule l'exception CDLA nécessite une notice dédiée.
  - [ ] Évaluer `rustls-platform-verifier` pour l'intégration au magasin de
    confiance système : sujet TLS distinct de la licence, sans blocage MVP.
- [x] Exécuter un test d'intégration du véritable binaire sur chaque runner :
  `--help`, `--version`, import/list/export atomique du Store chiffré, chemins
  avec espaces et Unicode, et absence de token Flex dans les sorties et CSV
  exportés. Le format KDBX interopérable reste un travail distinct : le Store
  actuellement testé est le format chiffré transitoire.
- [x] Validate a report through the real binary against a local schema fixture:
  the test covers a valid CSV and a column mismatch with its English error and
  non-zero exit status.
- [x] Validate a CSV with the extracted release binary on Unix and Windows,
  using an in-job schema fixture available even when rebuilding an older tag,
  in addition to the `--version` and `--help` archive smoke tests.
- [x] Corriger le smoke test de release : le fixture de schéma utilise le
  `version_number` numérique requis, et la matrice macOS suit désormais
  `ENABLE_MACOS` comme les builds ordinaires. Vérification : inspection du
  workflow et test ciblé du validateur de schéma.
- [x] Isoler l'adaptateur Flex pour exécuter le binaire contre un serveur HTTP
  local simulé : `SendRequest`, `GetStatement`, paramètres IBKR et archivage
  du CSV sont vérifiés sans compte ni token IBKR réel.
- [ ] Ajouter au serveur HTTP simulé les cas d'erreur, timeout et retry avec
  des délais de test contrôlables.
- [ ] Qualifier une solution PTY réellement multiplateforme pour le menu
  interactif ; couvrir navigation, annulation et saisie masquée avant de
  déclarer cette couche automatisée sur Windows et macOS.

## Configuration locale

- [x] Raccorder la projection YAML V1 au Store chiffré : `config yaml import`
  et `config yaml export` lisent et écrivent atomiquement le document complet,
  en préservant les extensions Keronext opaques sans leur attribuer de
  sémantique. Un import YAML reconstruit atomiquement la projection locale de
  téléchargement à partir des chemins de workspace ; les commandes et le menu
  de configuration CSV sont retirés. Vérifié par les tests de
  `ibkr-flex-core` et `ibkr-flex-cli`.

- [x] Renommer le champ CSV historique `api_key` en `flex_query_id` : les
  exports, templates et diagnostics emploient le nom non ambigu ; les imports
  acceptent encore `api_key` comme alias de migration, sans jamais le traiter
  comme un secret. Vérifié par les tests de `ibkr-flex-core` et de la CLI.

- [x] Introduire le contrat YAML V1 partagé avec la CLI Keronext dans
  `ibkr-flex-core` : validation de la projection publique, conservation
  sémantique des extensions opaques (notamment `keronext`) et rendu
  déterministe par alias de portefeuille. Les commandes CSV restent
  compatibles pendant la transition. Vérifié par `cargo test -p ibkr-flex-core`.

- [x] Garantir l'unicité des noms de portefeuille dans le socle public
  `ibkr-flex-core`, par comparaison insensible à la casse et aux espaces
  périphériques. Les imports et synchronisations valident l'état final avant
  toute écriture atomique et refusent deux UUID distincts portant le même nom ;
  le Store demeure inchangé en cas de refus. Vérifié par
  `cargo test -p ibkr-flex-core`, `cargo test -p ibkr-flex-cli --lib` et
  `cargo clippy --workspace --all-targets -- -D warnings`.
- [x] Commencer le modèle alpha multi-workspace dans le coffre chiffré
  transitoire : CSV explicite `workspace;portfolio;environment;query_type;query_id;token`,
  clé logique `(workspace, portfolio)`, chemins locaux séparés du CSV, refus
  des racines identiques/imbriquées lors de leur ajout, import atomique dans le
  coffre sans écrasement implicite, commandes `config workspace add|import`,
  `list workspaces|portfolios` et `fetch --workspace [--portfolio]`. Vérifié
  par `cargo test -p ibkr-flex-core`, `cargo test -p ibkr-flex-cli --lib` et
  `cargo clippy --workspace --all-targets -- -D warnings`. Il reste à faire la
  création interactive de répertoires et la suppression des commandes/formats
  historiques.
- [x] Migrer les règles de destination vers
  `workspace,path,portfolio_file` : le nom stable du CSV sous `input/` pilote
  le routage, tandis que l'UUID reste l'identité du Store/Keronext. Préserver
  l'ordre des règles pour `FIRST_MATCH` et `ALL_MATCH`, valider les noms de
  fichiers et les chemins, puis couvrir la synchronisation atomique et la
  distribution multi-workspace. Les identifiants Flex sont optionnels pour
  l'inventaire et la validation, mais une requête sans ID est explicitement
  ignorée au téléchargement. Les rapports sont écrits sous
  `<path>/<portfolio>/flex/<query_type>/<YYYY>/`. Vérifié par
  `cargo test --workspace` et
  `cargo clippy --workspace --all-targets -- -D warnings`.

- [x] Introduce a storage-agnostic `CredentialStore` contract. Collection
  download and direct `fetch` resolve their Flex token through that contract;
  the transitional encrypted vault is composed at the CLI boundary and an
  in-memory implementation covers deterministic tests. A KDBX adapter can
  implement the same contract later without changing collection code; it is
  not implemented or claimed as interoperable yet.
- [x] Do not load a `.env` file implicitly. Interactive use keeps Flex tokens
  in the local encrypted vault; automation receives variables explicitly from
  its execution environment. Direct downloads accept a configurable `--root`
  archive directory; interactive downloads always use resolved workspaces.
- [x] Use English by default for CLI prompts, progress, validation feedback,
  and errors, including the messages propagated from configuration CSV, store,
  schema, and Flex HTTP validation. The binary integration test asserts the
  `Error:` prefix and English Flex-token status.
- [x] Allow an existing IBKR Flex token to be replaced from the interactive
  menu: select an existing-token configuration, explicitly confirm the
  replacement, then enter the new token through the hidden prompt. Empty input
  or declined confirmation leaves the Store unchanged; no token is displayed.
  Verified by `cargo test -p ibkr-flex-cli --lib` and
  `cargo clippy -p ibkr-flex-cli --all-targets -- -D warnings`.
- [ ] Improve the interactive UX after the alpha: menu navigation, readability,
  first-use guidance, CSV-path configuration and consistency of confirmations
  and errors. This must not delay the Keronext MVP.

## Download workflow

- [x] Add reusable schema validation modes: `compatible` is the default and
  selects the highest matching version by numeric order, accepts reordered and
  additional columns through a name-based mapping, and emits only the required
  unknown-column warning. `strict` preserves exact ordered-header validation
  through `--schema-mode strict`; existing row-integrity checks remain active.
  Verified by core validator tests and CLI checks.

- [x] Allow an optional per-Flex-Query `min_date` in source CSV rows,
  validated as `YYYYMMDD` and persisted in the Store. The interactive
  inventory and download workflow consider at most the last twelve closed
  months and never request a month whose last day precedes that query's
  inclusive bound. An exact IBKR no-statement response atomically advances
  only the affected query to the following month, never relaxing an existing
  value. Verified by core CSV/store and CLI month-boundary tests.

- [x] Version schema files independently from accounting periods: all schema
  JSON files retain only `version_number`, `sections` and `columns`; immutable
  `vN.json` versions are loaded numerically, with the highest version
  recommended for new reports. Existing CSVs are detected by an exact header
  match against every known version. Cash V2 adds `DividendType` between
  `Type` and `TradeID`, while Cash V1 remains accepted. Verified by
  `cargo test --workspace` and
  `cargo clippy --workspace --all-targets -- -D warnings`.

- [x] Allow an interactive download run to select one configured Flex Query
  type before the inventory (for example `cash` or `trades`), or all types.
  The selection filters the inventory preview, missing-report count and
  download calls without changing the stored configuration. Verified by
  `cargo test -p ibkr-flex-cli --lib` and
  `cargo clippy -p ibkr-flex-cli --all-targets -- -D warnings`.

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
- [x] Treat the exact IBKR response `Statement is not available.` as an
  expected no-data condition: do not retry it, and stop requesting older
  months for that Flex Query in the current portfolio run. Other errors retain
  the interactive retry/skip workflow. Verified by
  `cargo test -p ibkr-flex-cli --lib` and
  `cargo clippy -p ibkr-flex-cli --all-targets -- -D warnings`.
- [x] Build an in-memory, schema-validating monthly inventory from workspace
  files. A valid file name contains exactly two separated `YYYYMMDD` dates in
  one month; multi-month and invalid files are reported and excluded. The
  interactive menu first lists the missing reports and their destination
  workspaces for the last twelve closed months, then offers `GO`/`SKIP`/`QUIT`.
  It downloads only missing reports and refreshes the inventory after each
  successful distribution. Generated names
  follow `flex.<query_id>.<QueryType>.<start>.<end>.csv`; no existing user
  file is renamed. A downloaded CSV is schema-validated before it is written.
  A rejected download is preserved without overwrite under `sandbox/` for
  manual validation; the same `validate FILE --type QUERY_TYPE` workflow is
  available as a CLI command and from the interactive menu.
  Direct downloads are restricted to a single calendar month. The binary test
  covers independent inventories in two workspaces plus excluded multimonth
  and malformed filenames. Several valid files for one monthly key remain
  available but are reported, with their paths, as a non-blocking warning.
- [x] Validate all nine supported Flex Query types against downloaded IBKR
  reports (`2026-11`). Empty `interest_accruals`, `lent` and `options_paid`
  reports are accepted with the expected warning.

## Configuration CSV et Store local

- [x] Importer les CSV individuels de `conf/flex-queries/input/` dans une
  unique transaction du Store, puis reconstruire sur confirmation la vue
  informative `output/` avec le même nom de fichier ; `output/` n'est jamais
  relu et le Store reste la source des UUID. Les Flex tokens ne sont exportés
  qu'après confirmation explicite, tandis que
  leur présence est visible via `is_flex_token=yes` et dans `view`. Vérifié par
  `cargo test -p ibkr-flex-cli` et `cargo test -p ibkr-flex-core`, dont le
  scénario `output` masqué → parsing → Store neuf.
- [x] Import and export the Excel-compatible configuration CSV. Import is
  previewed and uses an explicit `merge` or `replace` strategy; export never
  contains Flex tokens. The Store applies the prepared snapshot atomically.
- [x] Use Store configurations for the interactive menu, `list flex`, and
  `fetch --uuid`; individual portfolio TOML files are no longer read at
  runtime. `config complete-tokens` prompts portfolio by portfolio for missing
  tokens.
- [x] Delete the legacy TOML profile parser and legacy vault association
  implementation. Collection configuration is exclusively CSV/Store based.
