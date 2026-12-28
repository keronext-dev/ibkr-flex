# ibkr-flex

`ibkr-flex` is a command-line tool for downloading, locally archiving, and
validating Interactive Brokers Flex Query CSV reports.

It is designed for users who want a structured, reproducible local copy of
their IBKR data. Reports remain on the local filesystem and can be archived or
consumed by other tools and data-processing pipelines.

## Setup

Create a Flex Web Service token in the IBKR Client Portal. Put source CSVs in
`conf/flex-queries/input/`, then start the encrypted local Store:

```sh
cargo run -- interactive
```

When the Store is empty, the guided menu imports the files from `input` before
showing the download menu. It then offers to export an informational view to
`conf/flex-queries/output/`. The export may be cleared only after explicit
confirmation. It asks separately whether the Flex token may be included; the
default is `no`. In both cases, `is_flex_token` records whether the Store
contains a token, without revealing it. It is never an input to the workflow.
No `.env` file, shell variable, or `vault:` reference needs to be entered by a
normal user. The CLI does not load `.env` files: automation must provide its
explicit environment variables through its execution environment.

The current public adapter resolves `env:VARIABLE_NAME` references. The guided
menu explicitly uses a password-protected KDBX 4.1 vault; the plaintext
development backend is never selected by the CLI. The default vault is
`ibkr-flex.kdbx`; Keronext API keys reside separately in a private
`keronext.kdbx` vault. Never pass a token
as a command-line argument, commit it,
include it in source code or logs, or share it in an issue or bug report.

For client-facing handling of configuration, vault, download, validation and
scan failures, see [Troubleshooting and client error procedure](TROUBLESHOOTING.md).

## Flex Query configuration

### Workspaces (alpha, nouveau format)

Le coffre KDBX 4.1 peut contenir plusieurs workspaces indépendants. Il est
interoperable avec KeePassXC ; la CLI reste la seule interface qui interprète
la configuration Keronext.
Le nouveau CSV ne réutilise pas le schéma historique et n'a pas de workspace
par défaut : ses colonnes, dans cet ordre, sont
`workspace;portfolio;environment;query_type;query_id;token`. Les séparateurs
`,` sont aussi acceptés à l'import. `environment` vaut `live` ou `paper`.

Le chemin local est une propriété de la machine et du coffre, jamais du CSV.
Il doit être configuré explicitement avant l'import ; les racines ne peuvent
être ni identiques ni imbriquées (après résolution des liens symboliques) :

```sh
ibkr-flex-cli config workspace add prod /archives/ibkr/prod \
  --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE
ibkr-flex-cli config workspace import conf/workspaces.csv \
  --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE
ibkr-flex-cli list workspaces --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE
ibkr-flex-cli list portfolios --workspace prod --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE
ibkr-flex-cli fetch --workspace prod --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE
```

L'import prépare et remplace le snapshot du coffre en une opération : en cas
d'erreur, aucun portefeuille partiellement importé n'est persistant. Une
configuration existante n'est jamais modifiée implicitement. Les rapports sont
écrits dans `<racine-workspace>/<portfolio>/flex/<query_type>/<YYYY>/`. Les tokens
ne sont jamais affichés. Ce format alpha n'importe pas les anciens CSV : la
migration explicite et le menu workspace restent à achever.

Each source CSV under `conf/flex-queries/input/` requires the semicolon-separated
columns `portfolio;portfolio_type;flex_query`. It can additionally contain
`flex_query_id` and `min_date`, both optional. `min_date` is an inclusive lower bound written as
`YYYYMMDD`: the interactive workflow never requests a monthly period whose
last day is earlier than that date. For example, `20260115` still allows the
January 2026 report, but excludes December 2025 and older months. Without it,
the workflow considers the usual last twelve closed months. Without `flex_query_id`
the query can be inventoried and validated but cannot be downloaded.
`min_date` belongs to the `flex_query` on its row, not to the whole portfolio.
When IBKR returns the exact no-data response for a month, the Store advances
only that query's `min_date` to the first day of the following month. It never
lowers an existing bound, so later interactive runs do not ask that query for
the month or older ones again.
When supplied, it is the numeric Flex Query ID. The former `api_key` column is
accepted only as a migration alias; it is never an API key or secret. The
optional `uuid`, `schema_version` and `flex_token` columns are accepted when a
previous export is copied into `input`; `is_flex_token` is also accepted as an
optional status column. UUIDs are read from the Store, which is
the source of truth; existing Store entries are not overwritten. The export
writes one normalized CSV for each source CSV, preserving its filename (for
example `input/perso.csv` becomes `output/perso.csv`). Back up `conf/`: it is
local and ignored by Git.

### YAML exchange projection

The YAML 1.0.1 projection is stored atomically in the encrypted vault and can be
round-tripped without interpreting Keronext extensions such as
`organization_id`, `organization_alias`, `portfolio_id`, and `account_id`:

```sh
ibkr-flex-cli config yaml import conf/flex-queries/configuration-ib.yaml \
  --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE
ibkr-flex-cli config yaml export configuration-ib.yaml \
  --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE
# Explicit secret export:
ibkr-flex-cli config yaml export configuration-ib.yaml \
  --include-flex-tokens \
  --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE
```

The YAML document is the configuration format for Flex downloads. Each
workspace declares its local archive `path`; importing it atomically replaces
the Store's download projection while preserving tokens for unchanged
workspace/portfolio aliases. CSV files remain the downloaded IBKR reports,
not configuration.

`schema_version` versions this document contract, independently from the CLI
release. Version 1.0.1 is the current supported format. The integer version 1
is normalized in memory when it already has the 1.0.1 workspace structure;
an older V1 document without the required workspace archive path produces a
migration diagnostic instead.

`flex_token` is optional. Interactive YAML export asks whether to include it;
the non-interactive form omits it unless `--include-flex-tokens` is supplied.

### Scan of Flex CSV fields

`conf/flex-queries/scan.yaml` independently maps a semantic field name to the
physical CSV column selected in each Flex Query. `defaults.fields` applies to
all query types; a query-specific mapping adds fields or overrides only the
same semantic field. This lets a local client discover compatible accounts,
currencies or asset classes without putting Keronext rules into this project.

```sh
ibkr-flex-cli scan --config conf/flex-queries/scan.yaml \
  --flex-query cash path/to/flex-cash.csv
```

The command streams one or more CSV files of the given type and prints a
deterministic JSON object containing distinct non-empty values. It fails with
the mapped semantic field and physical column when a CSV is incompatible.

Create the required Flex Queries in the IBKR Client Portal and record their
numeric IDs in the CSV. The KDBX Store `ibkr-flex.kdbx` contains the generated
configuration and tokens, with each token stored separately from the output.
A token is not tied to one report type such as
`cash` or `trades`: one token serves the Flex Queries that IBKR authorizes for
that configuration.

The Store is a password-protected KDBX 4.1 file using Argon2id. Its root
contains a `configuration` entry with the full YAML in the `yaml` field, and
one protected-password entry named `flex-token:<uuid>` per Flex token.
The implementation is pinned to `kplib = "=0.20.4"`; its Rust API is hidden
behind the vault facade. Every successful replacement is atomic and retains
the preceding encrypted file as `ibkr-flex.kdbx.bak`; only one writer may
change a vault at a time.

Use `list flex` to inspect every stored configuration and Query ID without
exposing a credential value:

```sh
ibkr-flex-cli list flex --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE
ibkr-flex-cli fetch cash --uuid 550e8400-e29b-41d4-a716-446655440000 --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE
```

The currently configured query types are:

- `cash`
- `dividends_accruals`
- `interest_accruals`
- `lent`
- `nav_base`
- `options_paid`
- `pnl`
- `st_of_funds`
- `trades`

Each query type has a schema directory, for example
[`schemas/flex/cash/`](schemas/flex/cash/). Each JSON file in that directory
defines one version and records its expected CSV columns.

Each schema includes a positive integer `version_number`, `sections` and the
expected `columns`. Published files are immutable and named
`v1.json`, `v2.json`, and so on. The highest numeric version is recommended
for new downloads; validation instead matches the CSV header against every
known version, independently from its accounting period.

## Usage

List the configured Flex Queries and their query IDs:

```sh
cargo run -- list flex --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE
```

After a release build, the direct equivalent is:

```sh
./target/release/ibkr-flex-cli list flex --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE
```

The interactive menu inventories the configured workspaces, then proposes all
complete calendar months from the first archived report for each portfolio and
Flex Query type, subject to its configured minimum date. If no archived report or configured minimum date is available,
it falls back to the last twelve complete calendar months. It only downloads
missing monthly reports and writes them to the resolved workspace as
`<portfolio>/flex/<query_type>/<YYYY>/flex.<query_id>.<QueryType>.<start>.<end>.csv`.
Before the inventory, select one configured Flex Query type such as `cash` or
`trades`, or select all types. The selection limits both the missing-report
preview and the downloads for that interactive run.
The direct `fetch` command also accepts only a single calendar month; it
defaults to the last complete month:

```sh
cargo run -- fetch cash --uuid 550e8400-e29b-41d4-a716-446655440000 --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE
```

Choose another local archive root for a direct fetch with `--root`:

```sh
cargo run -- fetch cash --uuid 550e8400-e29b-41d4-a716-446655440000 --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE --root /chemin/vers/mes-archives
```

Inspect the local monthly inventory and validation errors with:

```sh
cargo run -- inventory --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE
```

### Build and run the binary

Build an optimized binary:

```sh
cargo build --release
```

Then run it directly, without Cargo:

```sh
./target/release/ibkr-flex-cli fetch cash --uuid 550e8400-e29b-41d4-a716-446655440000 --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE
```

Use `--date` for a year, month, or day:

```sh
cargo run -- fetch cash --uuid 550e8400-e29b-41d4-a716-446655440000 --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE --date 2026
cargo run -- fetch cash --uuid 550e8400-e29b-41d4-a716-446655440000 --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE --date 2026-08
cargo run -- fetch cash --uuid 550e8400-e29b-41d4-a716-446655440000 --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE --date 2025-08-03
```

Use `--from` and `--to` for an arbitrary inclusive range:

```sh
cargo run -- fetch cash --uuid 550e8400-e29b-41d4-a716-446655440000 --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE --from 2025-08-03 --to 2025-08-10
```

For a completed year, `--date 2025` requests the period from 2025-01-01 to
2025-12-31. Do not use `--date 2026` while 2026 is still in progress: it
would include future dates. Instead, request the available portion explicitly,
for example:

```sh
cargo run -- fetch cash --uuid 550e8400-e29b-41d4-a716-446655440000 --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE --from 2026-01-01 --to 2026-09-26
```

The maximum range is 365 days, matching the IBKR limit. It may be reduced for
an invocation with `--max-days N` (between 1 and 365).

To change a Query ID, export the configuration CSV, edit it in Excel, then
import it with an explicit `merge` or `replace` strategy. Exports leave
`flex_token` empty; blank cells preserve existing tokens on import. Use
`config complete-tokens --vault-file ibkr-flex.kdbx --passphrase-env IBKR_FLEX_STORE_PASSPHRASE`
to fill missing tokens portfolio by portfolio.

Validate a CSV against the schema of its declared Flex Query type:

```sh
cargo run -- validate --type cash downloads/perso/cash/2025/2025-10.csv
```

The equivalent direct invocation is:

```sh
./target/release/ibkr-flex-cli validate --type cash downloads/perso/cash/2025/2025-10.csv
```

Validation defaults to `compatible`: it selects the highest numeric schema
version whose required columns are all present, accepts changed column order
and extra columns, and warns about those unknown columns. The mapping is built
by column name; the source CSV is never modified. Use
`--schema-mode strict` to require the exact ordered column list, or specify
`--schema-mode compatible` explicitly. Both modes retain duplicate-header and
data-row-width checks. The filename is not used to select a schema. When an
older known schema is detected, validation succeeds and reports both its
version and the latest available version.

The interactive menu contains the same validation workflow. If a report
downloaded by the CLI fails validation, it is never written to a workspace;
the original CSV is retained under
`<workspace>/<portfolio>/flex/<type>/sandbox/<year>/` for manual inspection.
A repeated rejected download receives a `.rejected-N`
suffix and never overwrites an earlier sandbox file.

## Local storage

Reports are kept locally using a predictable layout:

```text
downloads/
└── perso/
    ├── cash/
    │   └── 2025/
    │       └── 2025-10.csv
    └── trades/
        └── 2025/
            └── 2025-10.csv
```

The archive belongs to you and can be backed up, moved, or processed
independently from `ibkr-flex`.

## FAQ — configuration CSV synchronization

**Why does a removed input CSV still appear in `output/`?**

The interactive configuration action and `config import-directory` both
synchronize `input/` with the encrypted Store. `output/` remains an
informational export of that Store, not an input source.

**How do I make the Store match `input/`?**

Use the interactive synchronization action, or run:

```sh
ibkr-flex-cli config sync-directory conf/flex-queries/input \
  --vault-file ibkr-flex.kdbx \
  --passphrase-env IBKR_FLEX_STORE_PASSPHRASE
```

It first lists the source files to add, update, and remove, then asks for a
confirmation. For automation, `--confirm APPLY` is that explicit confirmation.
An empty input directory is refused, so it cannot accidentally erase the Store.

The synchronization prepares a complete replacement snapshot. Additions,
updates, and deletions are committed together, atomically; cancellation or an
error leaves the Store unchanged. After a successful synchronization, export
again to rebuild `output/` without the removed files.

`workspace.csv` is synchronized in the same transaction when it is found in
`input/workspace.csv` or beside that directory at
`conf/flex-queries/workspace.csv`. Its rules are validated against the input
CSV filenames of the configuration batch before the Store is changed.

Each rule keeps the columns `workspace,path,portfolio_file`. `portfolio_file`
is the stable name of one source file under `input/`; it is used for routing,
whereas the UUID remains an internal Store/Keronext identity. Several rules may
target the same file: `FIRST_MATCH` keeps the first one and `ALL_MATCH`
distributes to every distinct workspace. For example:

```csv
workspace;path;portfolio_file
cto;$HOME/keronext/cto;perso.csv
shared;$HOME/keronext/shared;perso.csv
```

## Scope

`ibkr-flex` retrieves and locally archives IBKR Flex Query data. It does not
provide portfolio management, accounting, analytics, reconciliation, remote
storage, or user/account management.

## Project status

> **Frozen for feature development (pre-1.0).**

The current feature set is frozen while Keronext develops its separate private
client. Only security, data-integrity, or release-blocking fixes are expected
here. The interfaces, query configurations, and file conventions remain
pre-1.0 and may change in a future explicitly announced release.

## Continuous integration and releases

Development uses short `feature/*`, `fix/*`, and `chore/*` branches with Draft
Pull Requests into `main`. The required local commands, merge rules, workflow
responsibilities, and GitHub branch-protection settings are documented in
[DEVELOPMENT_WORKFLOW.md](DEVELOPMENT_WORKFLOW.md).

GitHub Actions separates CI quality/security/licences from release builds: CI
checks formatting, Clippy, tests, RustSec advisories and dependency licences;
the build workflow compiles and smoke-tests Linux x86_64, Windows x86_64, and
macOS ARM64. Feature branches run through their PR only, and obsolete runs are
cancelled when a newer commit is pushed. The binary integration scenario covers
`--help`, `--version`, encrypted-store import/list/export, Unicode and
space-containing paths, and the absence of Flex tokens from visible output and
exported CSV files. The Store is a password-protected, interoperable KDBX 4.1
implementation.

The download integration test runs the CLI against a local simulated Flex HTTP
service. `IBKR_FLEX_BASE_URL` is a test hook used by that scenario; normal use
continues to call the Interactive Brokers Flex service.

Releases are rebuilt only from an existing `vX.Y.Z` tag whose commit is
reachable from `main`. The workflow validates the package version, packages
every required platform, then generates `SHA256SUMS`. It creates or reuses a
draft release and publishes it only after the complete build matrix succeeds.
After a failed run, use **Actions → Release → Run workflow** with the existing
tag (for example `v0.1.0-alpha.2`); do not delete or recreate it. The manual
run compiles the tag's commit even when the selected workflow branch differs.
Existing release assets are never overwritten: resolve a failed draft
explicitly before rerunning the workflow.

Windows x86_64 releases use the MSVC target with a statically linked C runtime.
They run on a supported Windows x64 installation without a separately
installed Visual C++ Redistributable. The release workflow checks the PE imports
of the executable extracted from the ZIP and rejects Visual C++ runtime DLLs;
normal Windows system DLLs remain operating-system dependencies. See
[RELEASE.md](RELEASE.md#windows-runtime-qualification) for the clean-VM
qualification procedure.

Release builds deliberately do not use the GitHub Actions Cargo cache. This
avoids consuming an artifact that a branch workflow could otherwise influence;
the additional build time is an intentional release-security trade-off.

Dependency licences are enforced in CI and before every release with pinned
`cargo-deny 0.22.3`. Install and run the same check locally with:

```sh
cargo install --locked cargo-deny --version 0.22.3
./scripts/check-quality.sh
./scripts/check-security-and-licenses.sh
```

The allow-list and the current qualification result are documented in
[deny.toml](deny.toml) and [DEPENDENCY-LICENSES.md](DEPENDENCY-LICENSES.md).
The checks are intentionally blocking: do not add licence or advisory
exceptions merely to make a build pass.

The interactive terminal rendering, window resizing, and OS security warnings
remain manual checks. Simulated HTTP download scenarios and pseudo-terminal
tests are deliberately tracked as follow-up work; no platform is declared
fully validated for those behaviours yet.

## Disclaimer

This independent open-source project is not affiliated with, endorsed by, or
sponsored by Interactive Brokers LLC. Interactive Brokers, IBKR, and related
trademarks are the property of their respective owners. Users are responsible
for complying with Interactive Brokers' terms and requirements.

## License

Licensed under the Apache License, Version 2.0. See [LICENSE](LICENSE) for
details.
