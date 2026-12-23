# Agent guide — ibkr-flex

## Scope and architecture

This Rust workspace downloads, archives and validates IBKR Flex reports locally.
The CLI in `src/cli.rs` coordinates commands; `fetch`, `inventory`, `schema`
and `validate` handle downloads and report validation; configuration and store
modules manage workspaces and local persistence. `crates/ibkr-flex-core` holds
configuration and scan logic, while the credentials and vault crates provide
credential storage abstractions and the encrypted vault. Keep business behavior
separate from filesystem, network and credential adapters where practical.
Follow existing Rust conventions, keep changes focused and preserve public
contracts unless a change is explicitly agreed.

## Knowledge discovery

Use progressive discovery and targeted queries to understand structure and
dependencies. Graphify and Serena are optional: use them when available and
appropriate, and otherwise explore the source directly. Contributors do not
need to install or configure MCP servers. Read relevant source to establish
behavior and verify implementation details before making changes; skip graph
exploration when the relevant files or symbols are already known.

Graphs are derived artifacts, not authoritative or necessarily current with the
working tree. Distinguish extracted from inferred relationships, account for
truncated results, and do not infer missing dependencies from missing edges. Do
not regenerate graphs or restart servers automatically without authorization.
Treat graphs like their source and do not disclose them to unauthorized services.

## Development and validation

- Before significant behavior changes, identify the relevant public issue or
  specification, requirements and acceptance criteria. Clarify ambiguity that
  materially affects behavior, data integrity, security or architecture; do not
  silently invent requirements.
- Design functional scenarios, inputs, expected outcomes and failure cases
  before implementation. For significant or high-risk changes, obtain human
  approval of those scenarios before implementing business logic. Source
  exploration and defining interfaces may precede executable tests.
- Write failing tests for those scenarios, implement the behavior, and refactor.
  Add regression tests for bugs. Additional scenarios may emerge during work;
  justify changes to approved expectations against the requirements, not merely
  the implementation. Apply the process proportionally to the change.
- Select validation by risk: Flex protocol and response handling; CSV schemas,
  malformed or incomplete data; network failures, timeouts and retries; download
  integrity and recovery; workspaces, configuration and filesystem behavior;
  Linux, Windows and macOS compatibility; and credential and data protection.
  Use deterministic tests and simulated services where appropriate. Passing
  tests or high code coverage alone do not prove complete requirements coverage.
- For significant changes, map requirements and invariants to test evidence in
  the PR. Report actual commands and results, assumptions, deviations, untested
  or partially tested scenarios, manual checks and residual risks. Do not claim
  validation that was not performed. Targeted review remains appropriate for
  security-sensitive and data-integrity changes.

## Build and checks

- `cargo build --locked` builds the CLI; `cargo test --workspace --locked` runs
  workspace tests. Run relevant targeted tests during development.
- `./scripts/check-quality.sh` runs formatting, workspace Clippy and tests as in
  CI. Run `cargo fmt --all` before committing Rust changes.
- `./scripts/check-security-and-licenses.sh` runs the existing advisory and
  license checks; it requires `cargo-deny 0.22.3` and registry access. Do not
  install tools or add dependencies implicitly.
- Respect installed Git hooks; do not bypass them without explicit authorization.
  Local checks do not replace CI. Record unavailable checks and their reasons.

## Security and contributions

Never commit or disclose Flex tokens, vault passwords, real IBKR reports,
account identifiers, personal financial data or private configuration. Use
synthetic fixtures and keep secrets out of logs, issues, PRs and graph artifacts.
Check staged changes and relevant commit history before publishing. Report a
suspected exposure privately through an appropriate maintainer channel.

Follow `DEVELOPMENT_WORKFLOW.md` and `DEVELOPMENT_HOOKS.md` for branch, pull
request and hook conventions. Keep PRs focused, explain user-visible changes,
link the public issue when available, and provide reviewable validation evidence.
Only publish explicitly authorized public content; preserve private instructions
and data outside this repository. Do not introduce CI mechanisms, dependencies
or infrastructure solely to enforce this guide.
