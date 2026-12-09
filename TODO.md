# ibkr-flex — remaining work

## CI/CD et release

- [x] Ajouter une CI GitHub Actions : formatage, Clippy, tests et smoke tests
  sur Linux x86_64, Windows x86_64 et macOS ARM64 pour les pull requests et
  les déclenchements manuels ; les pushes de branche gardent le contrôle Linux
  rapide.
- [x] Run the Windows/macOS matrix every night at 02:30 UTC only when the
  default branch differs from the last successful scheduled CI run. Pushes
  keep Linux-only validation; pull requests and manual runs retain the full
  matrix.
- [x] Ajouter une release en deux temps : le tag ou une exécution manuelle
  reconstruit strictement le commit tagué, valide et archive les binaires ; la
  publication GitHub n'intervient qu'après succès de toute la matrice P0, avec
  checksums SHA-256. Une release existante doit être un brouillon ; aucun asset
  n'est écrasé silencieusement.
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
- [x] Isoler l'adaptateur Flex pour exécuter le binaire contre un serveur HTTP
  local simulé : `SendRequest`, `GetStatement`, paramètres IBKR et archivage
  du CSV sont vérifiés sans compte ni token IBKR réel.
- [ ] Ajouter au serveur HTTP simulé les cas d'erreur, timeout et retry avec
  des délais de test contrôlables.
- [ ] Qualifier une solution PTY réellement multiplateforme pour le menu
  interactif ; couvrir navigation, annulation et saisie masquée avant de
  déclarer cette couche automatisée sur Windows et macOS.

## Configuration locale

- [x] Introduce a storage-agnostic `CredentialStore` contract. Collection
  download and direct `fetch` resolve their Flex token through that contract;
  the transitional encrypted vault is composed at the CLI boundary and an
  in-memory implementation covers deterministic tests. A KDBX adapter can
  implement the same contract later without changing collection code; it is
  not implemented or claimed as interoperable yet.
- [x] Do not load a `.env` file implicitly. Interactive use keeps Flex tokens
  in the local encrypted vault; automation receives variables explicitly from
  its execution environment. Both interactive and direct downloads accept a
  configurable `--root` archive directory.
- [x] Use English by default for CLI prompts, progress, validation feedback,
  and errors, including the messages propagated from configuration CSV, store,
  schema, and Flex HTTP validation. The binary integration test asserts the
  `Error:` prefix and English Flex-token status.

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
