//! YAML exchange projection stored independently from the CSV transition data.
//!
//! The document is canonicalized on write and kept as one opaque vault entry.
//! This lets the public CLI carry Keronext extensions without interpreting
//! `organization_id`, `portfolio_id`, or `account_id`.

use ibkr_flex_core::{YamlConfiguration, export_yaml_configuration, parse_yaml_configuration};
use keronext_credentials_core::SecretValue;
use keronext_vault_core::EncryptedVault;

const YAML_CONFIGURATION_REFERENCE: &str = "vault:ibkr-flex-yaml-configuration";

pub fn replace(
    vault: &EncryptedVault,
    passphrase: &str,
    configuration: &YamlConfiguration,
) -> crate::Result<()> {
    let mut snapshot = vault
        .snapshot(passphrase)
        .map_err(|_| "The store could not be unlocked.".to_owned())?;
    replace_in_snapshot(&mut snapshot, configuration)?;
    vault
        .replace_snapshot(snapshot, passphrase)
        .map_err(|_| "The store could not be replaced atomically.".to_owned())
}

pub fn replace_in_snapshot(
    snapshot: &mut std::collections::BTreeMap<String, SecretValue>,
    configuration: &YamlConfiguration,
) -> crate::Result<()> {
    snapshot.insert(
        YAML_CONFIGURATION_REFERENCE.to_owned(),
        SecretValue::new(export_yaml_configuration(configuration)?),
    );
    Ok(())
}

pub fn load(vault: &EncryptedVault, passphrase: &str) -> crate::Result<YamlConfiguration> {
    let snapshot = vault
        .snapshot(passphrase)
        .map_err(|_| "The store could not be unlocked.".to_owned())?;
    let content = snapshot
        .get(YAML_CONFIGURATION_REFERENCE)
        .ok_or_else(|| "No YAML configuration is stored.".to_owned())?;
    parse_yaml_configuration(content.expose_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENRICHED: &str = r#"
schema_version: 1.0.1
workspaces:
  personal:
    path: /tmp/personal
    portfolios:
      - alias: cto
        portfolio_type: live
        flex_queries:
          cash: 42
        keronext:
          organization_id: organization-id
          organization_alias: personal
          portfolio_id: portfolio-id
          accounts:
            entries:
              - account_id: account-id
                alias: eur
"#;

    #[test]
    fn stores_and_reloads_opaque_keronext_extensions() {
        let path = std::env::temp_dir().join(format!(
            "ibkr-flex-yaml-store-{}-{}.secrets",
            std::process::id(),
            std::thread::current().name().unwrap_or("test")
        ));
        let _ = std::fs::remove_file(&path);
        let vault = EncryptedVault::with_kdf(
            &path,
            keronext_vault_core::KdfParameters {
                memory_kib: 8,
                iterations: 1,
                parallelism: 1,
            },
        )
        .unwrap();
        vault.initialize("passphrase").unwrap();
        let configuration = parse_yaml_configuration(ENRICHED).unwrap();

        replace(&vault, "passphrase", &configuration).unwrap();
        let reloaded = load(&vault, "passphrase").unwrap();

        assert_eq!(reloaded, configuration);
        let _ = std::fs::remove_file(path);
    }
}
