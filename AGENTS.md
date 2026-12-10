# Guide de travail des agents — ibkr-flex

## Contrôles locaux avant contribution

- Avant chaque commit touchant du code Rust, exécuter `cargo fmt --all`.
- Respecter les hooks Git installés ; ne jamais utiliser `git commit --no-verify`
  sans autorisation explicite.
- Avant de créer une PR, exécuter les contrôles DevSecOps pertinents. Les hooks
  locaux sont une barrière rapide et ne remplacent jamais la CI.
