use ibkr_flex_core::{WorkspacePortfolioConfiguration, WorkspaceResolutionStrategy, WorkspaceRule};
use keronext_credentials_core::SecretValue;
use keronext_vault_core::EncryptedVault;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

const WORKSPACE_PREFIX: &str = "vault:ibkr-flex-workspace:";
const PORTFOLIO_PREFIX: &str = "vault:ibkr-flex-portfolio:";
const TOKEN_PREFIX: &str = "vault:ibkr-flex-workspace-token:";
const RULES_REFERENCE: &str = "vault:ibkr-flex-workspace-rules";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct WorkspaceRuleSettings {
    #[serde(default)]
    strategy: WorkspaceResolutionStrategy,
    rules: Vec<WorkspaceRule>,
}

pub fn load_rules(
    vault: &EncryptedVault,
    passphrase: &str,
) -> crate::Result<(WorkspaceResolutionStrategy, Vec<WorkspaceRule>)> {
    let mut values = snapshot(vault, passphrase)?;
    let Some(value) = values.remove(RULES_REFERENCE) else {
        return Ok((WorkspaceResolutionStrategy::FirstMatch, Vec::new()));
    };
    let settings: WorkspaceRuleSettings = toml::from_str(&value.expose())
        .map_err(|_| "Invalid workspace rules in store.".to_owned())?;
    for rule in &settings.rules {
        if let Some(regex) = &rule.regex {
            regex::Regex::new(regex)
                .map_err(|_| "Invalid regex in stored workspace rule.".to_owned())?;
        }
    }
    Ok((settings.strategy, settings.rules))
}

/// Persists all rules and the selected strategy in one encrypted-vault
/// replacement. The input vector order is retained exactly.
pub fn replace_rules(
    vault: &EncryptedVault,
    passphrase: &str,
    strategy: WorkspaceResolutionStrategy,
    rules: &[WorkspaceRule],
) -> crate::Result<()> {
    let mut values = snapshot(vault, passphrase)?;
    replace_rules_in_snapshot(&mut values, strategy, rules)?;
    vault
        .replace_snapshot(values, passphrase)
        .map_err(|_| "The store could not be replaced atomically.".to_owned())
}

/// Adds workspace rules to an already prepared snapshot so callers can commit
/// them atomically with portfolio configuration changes.
pub fn replace_rules_in_snapshot(
    values: &mut BTreeMap<String, SecretValue>,
    strategy: WorkspaceResolutionStrategy,
    rules: &[WorkspaceRule],
) -> crate::Result<()> {
    for rule in rules {
        if let Some(regex) = &rule.regex {
            regex::Regex::new(regex).map_err(|_| "Invalid workspace regex.".to_owned())?;
        }
        let _ = resolve_path(&rule.path)?;
    }
    values.insert(
        RULES_REFERENCE.to_owned(),
        SecretValue::new(
            toml::to_string(&WorkspaceRuleSettings {
                strategy,
                rules: rules.to_vec(),
            })
            .map_err(|_| "Workspace rules could not be serialized.".to_owned())?,
        ),
    );
    Ok(())
}

/// Expands only the portable `$HOME` prefix. It deliberately does not perform
/// generic environment-variable expansion.
pub fn resolve_path(logical: &str) -> crate::Result<PathBuf> {
    let path =
        if logical == "$HOME" || logical.starts_with("$HOME/") || logical.starts_with("$HOME\\") {
            let home =
                dirs::home_dir().ok_or("The user home directory could not be determined.")?;
            let suffix = logical
                .strip_prefix("$HOME")
                .expect("prefix checked")
                .trim_start_matches(['/', '\\']);
            home.join(suffix)
        } else {
            PathBuf::from(logical)
        };
    if !path.is_absolute() {
        return Err("Workspace path must be absolute or start with $HOME.".to_owned());
    }
    std::fs::canonicalize(&path).map_err(|_| {
        format!(
            "Workspace path does not exist or is inaccessible: {}.",
            path.display()
        )
    })
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Workspace {
    pub name: String,
    pub root: PathBuf,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct StoredPortfolio {
    workspace: String,
    portfolio: String,
    environment: String,
    query_ids: BTreeMap<String, u64>,
}

pub fn load_workspaces(vault: &EncryptedVault, passphrase: &str) -> crate::Result<Vec<Workspace>> {
    let mut snapshot = snapshot(vault, passphrase)?;
    let keys = snapshot
        .keys()
        .filter(|key| key.starts_with(WORKSPACE_PREFIX))
        .cloned()
        .collect::<Vec<_>>();
    let mut values: Vec<Workspace> = Vec::new();
    for key in keys {
        let name = key.strip_prefix(WORKSPACE_PREFIX).expect("prefix checked");
        values.push(
            toml::from_str(&snapshot.remove(&key).expect("key exists").expose())
                .map_err(|_| format!("Invalid workspace in store: {name}."))?,
        );
    }
    values.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(values)
}

pub fn load_portfolios(
    vault: &EncryptedVault,
    passphrase: &str,
) -> crate::Result<Vec<WorkspacePortfolioConfiguration>> {
    let mut snapshot = snapshot(vault, passphrase)?;
    let keys = snapshot
        .keys()
        .filter(|key| key.starts_with(PORTFOLIO_PREFIX))
        .cloned()
        .collect::<Vec<_>>();
    let mut values = Vec::new();
    for key in keys {
        let stored: StoredPortfolio =
            toml::from_str(&snapshot.remove(&key).expect("key exists").expose())
                .map_err(|_| "Invalid portfolio in store.".to_owned())?;
        values.push(WorkspacePortfolioConfiguration {
            flex_token: snapshot
                .remove(&token_key(&stored.workspace, &stored.portfolio))
                .map(SecretValue::expose),
            workspace: stored.workspace,
            portfolio: stored.portfolio,
            environment: stored.environment,
            query_ids: stored.query_ids,
        });
    }
    values.sort_by(|a, b| a.key().cmp(&b.key()));
    Ok(values)
}

/// Persists a fully prepared import with one vault replacement. Existing
/// logical records are deliberately immutable in this alpha workflow.
pub fn import_new(
    vault: &EncryptedVault,
    passphrase: &str,
    workspaces: &[Workspace],
    portfolios: &[WorkspacePortfolioConfiguration],
) -> crate::Result<()> {
    let mut values = snapshot(vault, passphrase)?;
    for workspace in workspaces {
        let key = format!("{WORKSPACE_PREFIX}{}", workspace.name);
        if let Some(existing) = values.remove(&key) {
            let current: Workspace = toml::from_str(&existing.expose())
                .map_err(|_| format!("Invalid workspace in store: {}.", workspace.name))?;
            if current != *workspace {
                return Err(format!(
                    "Workspace {} already has a different path; change it explicitly.",
                    workspace.name
                ));
            }
            values.insert(
                key,
                SecretValue::new(
                    toml::to_string(&current)
                        .map_err(|_| "Workspace could not be serialized.".to_owned())?,
                ),
            );
        } else {
            values.insert(
                key,
                SecretValue::new(
                    toml::to_string(workspace)
                        .map_err(|_| "Workspace could not be serialized.".to_owned())?,
                ),
            );
        }
    }
    for portfolio in portfolios {
        let key = portfolio_key(&portfolio.workspace, &portfolio.portfolio);
        let proposed = stored(portfolio);
        if let Some(existing) = values.remove(&key) {
            let current: StoredPortfolio = toml::from_str(&existing.expose())
                .map_err(|_| "Invalid portfolio in store.".to_owned())?;
            if current != proposed {
                return Err(format!(
                    "Portfolio {}/{} already exists; it is not overwritten by import.",
                    portfolio.workspace, portfolio.portfolio
                ));
            }
            values.insert(
                key,
                SecretValue::new(
                    toml::to_string(&current)
                        .map_err(|_| "Portfolio could not be serialized.".to_owned())?,
                ),
            );
        } else {
            values.insert(
                key,
                SecretValue::new(
                    toml::to_string(&proposed)
                        .map_err(|_| "Portfolio could not be serialized.".to_owned())?,
                ),
            );
            if let Some(token) = &portfolio.flex_token {
                values.insert(
                    token_key(&portfolio.workspace, &portfolio.portfolio),
                    SecretValue::new(token),
                );
            }
        }
    }
    vault
        .replace_snapshot(values, passphrase)
        .map_err(|_| "The store could not be replaced atomically.".to_owned())
}

pub fn token_reference(
    workspace: &str,
    portfolio: &str,
) -> Result<keronext_credentials_core::CredentialReference, String> {
    keronext_credentials_core::CredentialReference::parse(token_key(workspace, portfolio))
        .map_err(|_| "Invalid workspace or portfolio in store.".to_owned())
}

fn snapshot(
    vault: &EncryptedVault,
    passphrase: &str,
) -> crate::Result<BTreeMap<String, SecretValue>> {
    vault
        .snapshot(passphrase)
        .map_err(|_| "The store could not be unlocked.".to_owned())
}
fn portfolio_key(workspace: &str, portfolio: &str) -> String {
    format!("{PORTFOLIO_PREFIX}{workspace}:{portfolio}")
}
fn token_key(workspace: &str, portfolio: &str) -> String {
    format!("{TOKEN_PREFIX}{workspace}:{portfolio}")
}
fn stored(value: &WorkspacePortfolioConfiguration) -> StoredPortfolio {
    StoredPortfolio {
        workspace: value.workspace.clone(),
        portfolio: value.portfolio.clone(),
        environment: value.environment.clone(),
        query_ids: value.query_ids.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault() -> (EncryptedVault, std::path::PathBuf) {
        let path =
            std::env::temp_dir().join(format!("ibkr-flex-workspace-store-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        (
            EncryptedVault::with_kdf(
                &path,
                keronext_vault_core::KdfParameters {
                    memory_kib: 8,
                    iterations: 1,
                    parallelism: 1,
                },
            )
            .unwrap(),
            path,
        )
    }

    fn portfolio(query_id: u64) -> WorkspacePortfolioConfiguration {
        WorkspacePortfolioConfiguration {
            workspace: "prod".to_owned(),
            portfolio: "cto".to_owned(),
            environment: "live".to_owned(),
            flex_token: Some("secret".to_owned()),
            query_ids: BTreeMap::from([("cash".to_owned(), query_id)]),
        }
    }

    #[test]
    fn imports_workspace_and_portfolio_atomically_without_overwrite() {
        let (vault, path) = vault();
        let root = std::env::temp_dir();
        import_new(
            &vault,
            "passphrase",
            &[Workspace {
                name: "prod".to_owned(),
                root: root.clone(),
            }],
            &[portfolio(42)],
        )
        .unwrap();
        assert_eq!(load_workspaces(&vault, "passphrase").unwrap().len(), 1);
        assert_eq!(
            load_portfolios(&vault, "passphrase").unwrap()[0].query_ids["cash"],
            42
        );

        assert!(import_new(&vault, "passphrase", &[], &[portfolio(43)]).is_err());
        assert_eq!(
            load_portfolios(&vault, "passphrase").unwrap()[0].query_ids["cash"],
            42
        );
        let _ = std::fs::remove_file(path);
    }
}
