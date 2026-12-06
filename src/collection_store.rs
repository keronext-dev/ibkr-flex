use ibkr_flex_core::{CollectionConfiguration, SynchronizationStrategy};
use keronext_credentials_core::SecretValue;
use keronext_vault_core::EncryptedVault;

const CONFIG_PREFIX: &str = "vault:ibkr-flex-config:";
const TOKEN_PREFIX: &str = "vault:ibkr-flex-token:";

pub fn load(
    vault: &EncryptedVault,
    passphrase: &str,
) -> crate::Result<Vec<CollectionConfiguration>> {
    let mut entries = vault
        .snapshot(passphrase)
        .map_err(|_| "Le Store ne peut pas être déverrouillé.".to_owned())?;
    let mut configurations = Vec::new();
    let references: Vec<_> = entries
        .keys()
        .filter_map(|reference| reference.strip_prefix(CONFIG_PREFIX).map(ToOwned::to_owned))
        .collect();
    for uuid in references {
        let value = entries
            .remove(&format!("{CONFIG_PREFIX}{uuid}"))
            .expect("snapshot key exists");
        let mut configuration: CollectionConfiguration = toml::from_str(&value.expose())
            .map_err(|_| format!("Configuration Store invalide : {uuid}."))?;
        configuration.flex_token = entries
            .remove(&format!("{TOKEN_PREFIX}{uuid}"))
            .map(SecretValue::expose);
        configurations.push(configuration);
    }
    configurations.sort_by(|left, right| left.uuid.cmp(&right.uuid));
    Ok(configurations)
}

pub fn apply(
    vault: &EncryptedVault,
    passphrase: &str,
    imported: &[CollectionConfiguration],
    strategy: SynchronizationStrategy,
) -> crate::Result<()> {
    let mut snapshot = vault
        .snapshot(passphrase)
        .map_err(|_| "Le Store ne peut pas être déverrouillé.".to_owned())?;
    let mut preserved_tokens = std::collections::BTreeMap::new();
    if strategy == SynchronizationStrategy::Replace {
        for configuration in imported
            .iter()
            .filter(|configuration| configuration.flex_token.is_none())
        {
            let reference = format!("{TOKEN_PREFIX}{}", configuration.uuid);
            if let Some(token) = snapshot.remove(&reference) {
                preserved_tokens.insert(reference, token);
            }
        }
        snapshot.retain(|reference, _| {
            !reference.starts_with(CONFIG_PREFIX) && !reference.starts_with(TOKEN_PREFIX)
        });
    }
    for imported in imported {
        let config_reference = format!("{CONFIG_PREFIX}{}", imported.uuid);
        let token_reference = format!("{TOKEN_PREFIX}{}", imported.uuid);
        let mut stored = imported.clone();
        stored.flex_token = None;
        snapshot.insert(
            config_reference,
            SecretValue::new(
                toml::to_string(&stored)
                    .map_err(|_| "Configuration impossible à sérialiser.".to_owned())?,
            ),
        );
        if let Some(token) = &imported.flex_token {
            snapshot.insert(token_reference, SecretValue::new(token));
        } else if let Some(token) = preserved_tokens.remove(&token_reference) {
            snapshot.insert(token_reference, token);
        }
    }
    vault
        .replace_snapshot(snapshot, passphrase)
        .map_err(|_| "Le Store ne peut pas être remplacé atomiquement.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibkr_flex_core::SynchronizationStrategy;
    use std::collections::BTreeMap;
    fn config(uuid: &str, token: Option<&str>) -> CollectionConfiguration {
        CollectionConfiguration {
            uuid: uuid.to_owned(),
            ibkr_login: "alice".to_owned(),
            environment: "production".to_owned(),
            ibkr_account_id: "U1".to_owned(),
            portfolio_name: "Demo".to_owned(),
            flex_token: token.map(str::to_owned),
            query_ids: BTreeMap::from([("cash".to_owned(), 1)]),
        }
    }
    #[test]
    fn merge_and_replace_preserve_a_missing_token_and_replace_removes_absent_configurations() {
        let path = std::env::temp_dir().join(format!("ibkr-flex-store-{}", std::process::id()));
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
        apply(
            &vault,
            "passphrase",
            &[
                config("550e8400-e29b-41d4-a716-446655440000", Some("token")),
                config("650e8400-e29b-41d4-a716-446655440000", Some("other")),
            ],
            SynchronizationStrategy::Merge,
        )
        .unwrap();
        apply(
            &vault,
            "passphrase",
            &[config("550e8400-e29b-41d4-a716-446655440000", None)],
            SynchronizationStrategy::Merge,
        )
        .unwrap();
        assert_eq!(
            load(&vault, "passphrase").unwrap()[0].flex_token.as_deref(),
            Some("token")
        );
        apply(
            &vault,
            "passphrase",
            &[config("550e8400-e29b-41d4-a716-446655440000", None)],
            SynchronizationStrategy::Replace,
        )
        .unwrap();
        let configurations = load(&vault, "passphrase").unwrap();
        assert_eq!(configurations.len(), 1);
        assert_eq!(configurations[0].flex_token.as_deref(), Some("token"));
        let _ = std::fs::remove_file(path);
    }
}
