# Guide de travail des agents — ibkr-flex

## Knowledge discovery and code exploration

- Use progressive discovery to limit unnecessary source reads and context.
  For initial repository discovery, architecture, components, dependencies,
  cross-module exploration, preliminary impact analysis and relevant entry
  points or symbols, prefer targeted queries to the `graphify-ibkr-flex` MCP
  server. Available tools include `graph_stats`, `god_nodes`, `query_graph` and
  `get_neighbors`; do not retrieve the entire graph unnecessarily.
- Use Serena for precise symbol and reference exploration and targeted code
  modifications. Graphify and Serena are complementary.
- Read relevant source whenever necessary to establish actual behavior,
  implementation details, invariants or correctness. Verify source before
  implementing changes; Graphify cannot replace that verification. Skip
  unnecessary graph exploration for straightforward tasks with known files or
  symbols.
- Treat the graph as a derived artifact, not an authority or a guaranteed
  representation of the current working tree or Git revision. Distinguish
  extracted from inferred relationships, account for truncated results, and do
  not infer that a missing relationship means no dependency exists. If the
  graph is unavailable, incomplete or outdated, fall back to Serena and direct
  source exploration. Do not regenerate it or restart MCP servers automatically
  without explicit authorization.
- Use only `graphify-ibkr-flex` for this repository. Preserve existing
  confidentiality and access controls: generated graphs have the same
  classification as their source repository. Do not transmit private graphs to
  unauthorized external services.

## Contrôles locaux avant contribution

- Avant chaque commit touchant du code Rust, exécuter `cargo fmt --all`.
- Respecter les hooks Git installés ; ne jamais utiliser `git commit --no-verify`
  sans autorisation explicite.
- Avant de créer une PR, exécuter les contrôles DevSecOps pertinents. Les hooks
  locaux sont une barrière rapide et ne remplacent jamais la CI.
