use ibkr_flex_core::{
    CollectionConfiguration, SynchronizationStrategy, validate_unique_portfolio_names,
};
use keronext_credentials_core::SecretValue;
use keronext_vault_core::EncryptedVault;

const CONFIG_PREFIX: &str = "vault:ibkr-flex-config:";
const TOKEN_PREFIX: &str = "vault:ibkr-flex-token:";

/// Returns the opaque credential reference used by the collection engine.
/// The UUID is public configuration metadata; the returned reference never
/// embeds the token value.
pub fn token_reference(
    uuid: &str,
) -> Result<keronext_credentials_core::CredentialReference, String> {
    keronext_credentials_core::CredentialReference::parse(format!("{TOKEN_PREFIX}{uuid}"))
        .map_err(|_| format!("Invalid store configuration: {uuid}."))
}

pub fn load(
    vault: &EncryptedVault,
    passphrase: &str,
) -> crate::Result<Vec<CollectionConfiguration>> {
    load_entries(vault, passphrase, true)
}

/// Loads collection metadata without materialising Flex tokens in the returned
/// configurations. Download paths must obtain the token through a
/// `CredentialStore` instead.
pub fn load_metadata(
    vault: &EncryptedVault,
    passphrase: &str,
) -> crate::Result<Vec<CollectionConfiguration>> {
    load_entries(vault, passphrase, false)
}

fn load_entries(
    vault: &EncryptedVault,
    passphrase: &str,
    include_tokens: bool,
) -> crate::Result<Vec<CollectionConfiguration>> {
    let mut entries = vault
        .snapshot(passphrase)
        .map_err(|_| "The store could not be unlocked.".to_owned())?;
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
            .map_err(|_| format!("Invalid store configuration: {uuid}."))?;
        if include_tokens {
            configuration.flex_token = entries
                .remove(&format!("{TOKEN_PREFIX}{uuid}"))
                .map(SecretValue::expose);
        }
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
        .map_err(|_| "The store could not be unlocked.".to_owned())?;
    apply_to_snapshot(&mut snapshot, imported, strategy)?;
    vault
        .replace_snapshot(snapshot, passphrase)
        .map_err(|_| "The store could not be replaced atomically.".to_owned())
}

/// Advances, but never relaxes, the persisted lower bound for one Flex Query.
/// The token entry is left untouched and the vault snapshot is replaced
/// atomically only when the candidate is more restrictive.
pub fn advance_query_min_date(
    vault: &EncryptedVault,
    passphrase: &str,
    uuid: &str,
    query_type: &str,
    candidate: &str,
) -> crate::Result<bool> {
    let mut snapshot = vault
        .snapshot(passphrase)
        .map_err(|_| "The store could not be unlocked.".to_owned())?;
    let reference = format!("{CONFIG_PREFIX}{uuid}");
    let value = snapshot
        .remove(&reference)
        .ok_or_else(|| format!("Stored configuration not found: {uuid}."))?;
    let mut configuration: CollectionConfiguration = toml::from_str(&value.expose())
        .map_err(|_| format!("Invalid store configuration: {uuid}."))?;
    if !configuration.query_ids.contains_key(query_type) {
        return Err(format!(
            "Stored Flex Query not found for {uuid}: {query_type}."
        ));
    }
    if configuration
        .query_min_dates
        .get(query_type)
        .is_some_and(|current| current.as_str() >= candidate)
    {
        return Ok(false);
    }
    configuration
        .query_min_dates
        .insert(query_type.to_owned(), candidate.to_owned());
    configuration.flex_token = None;
    snapshot.insert(
        reference,
        SecretValue::new(
            toml::to_string(&configuration)
                .map_err(|_| "Configuration could not be serialized.".to_owned())?,
        ),
    );
    vault
        .replace_snapshot(snapshot, passphrase)
        .map_err(|_| "The store could not be replaced atomically.".to_owned())?;
    Ok(true)
}

/// Adds collection changes to an already prepared snapshot. This allows a
/// caller to commit collection and workspace rules in one vault replacement.
pub fn apply_to_snapshot(
    snapshot: &mut std::collections::BTreeMap<String, SecretValue>,
    imported: &[CollectionConfiguration],
    strategy: SynchronizationStrategy,
) -> crate::Result<()> {
    let mut proposed = if strategy == SynchronizationStrategy::Merge {
        configurations_from_snapshot(snapshot)?
            .into_iter()
            .map(|configuration| (configuration.uuid.clone(), configuration))
            .collect()
    } else {
        std::collections::BTreeMap::new()
    };
    for configuration in imported {
        proposed.insert(configuration.uuid.clone(), configuration.clone());
    }
    validate_unique_portfolio_names(&proposed.into_values().collect::<Vec<_>>())?;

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
                    .map_err(|_| "Configuration could not be serialized.".to_owned())?,
            ),
        );
        if let Some(token) = &imported.flex_token {
            snapshot.insert(token_reference, SecretValue::new(token));
        } else if let Some(token) = preserved_tokens.remove(&token_reference) {
            snapshot.insert(token_reference, token);
        }
    }
    Ok(())
}

fn configurations_from_snapshot(
    snapshot: &std::collections::BTreeMap<String, SecretValue>,
) -> crate::Result<Vec<CollectionConfiguration>> {
    snapshot
        .iter()
        .filter_map(|(reference, value)| {
            reference
                .strip_prefix(CONFIG_PREFIX)
                .map(|uuid| (uuid, value))
        })
        .map(|(uuid, value)| {
            toml::from_str(value.expose_ref())
                .map_err(|_| format!("Invalid store configuration: {uuid}."))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibkr_flex_core::{
        SynchronizationStrategy, export_collection_configurations, parse_collection_configurations,
    };
    use std::collections::BTreeMap;
    fn config(uuid: &str, token: Option<&str>) -> CollectionConfiguration {
        CollectionConfiguration {
            uuid: uuid.to_owned(),
            source_filename: "demo.csv".to_owned(),
            account: "Demo".to_owned(),
            account_type: "live".to_owned(),
            query_min_dates: BTreeMap::new(),
            flex_token: token.map(str::to_owned),
            query_ids: BTreeMap::from([("cash".to_owned(), Some(1))]),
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
        let first = config("550e8400-e29b-41d4-a716-446655440000", Some("token"));
        let mut second = config("650e8400-e29b-41d4-a716-446655440000", Some("other"));
        second.account = "Other".to_owned();
        apply(
            &vault,
            "passphrase",
            &[first, second],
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
        assert_eq!(
            load_metadata(&vault, "passphrase").unwrap()[0].flex_token,
            None
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn imports_a_token_redacted_output_csv_into_a_new_store() {
        let path = std::env::temp_dir().join(format!(
            "ibkr-flex-output-import-{}-{}",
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
        let output = export_collection_configurations(&[config(
            "550e8400-e29b-41d4-a716-446655440000",
            Some("never-exported"),
        )])
        .unwrap();
        assert!(!output.contains("never-exported"));
        assert!(output.contains(",yes\n"));

        let imported = parse_collection_configurations(&output).unwrap();
        apply(
            &vault,
            "passphrase",
            &imported,
            SynchronizationStrategy::Merge,
        )
        .unwrap();

        let restored = load(&vault, "passphrase").unwrap();
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].uuid, "550e8400-e29b-41d4-a716-446655440000");
        assert_eq!(restored[0].query_ids["cash"], Some(1));
        assert!(restored[0].flex_token.is_none());

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn refuses_a_case_insensitive_duplicate_name_without_mutating_the_store() {
        let path = std::env::temp_dir().join(format!(
            "ibkr-flex-duplicate-name-{}-{}",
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
        apply(
            &vault,
            "passphrase",
            &[config(
                "550e8400-e29b-41d4-a716-446655440000",
                Some("token"),
            )],
            SynchronizationStrategy::Merge,
        )
        .unwrap();
        let mut duplicate = config("650e8400-e29b-41d4-a716-446655440000", Some("other"));
        duplicate.account = "demo".to_owned();

        let error = apply(
            &vault,
            "passphrase",
            &[duplicate],
            SynchronizationStrategy::Merge,
        )
        .unwrap_err();

        assert!(error.contains("Duplicate portfolio name"));
        assert_eq!(load(&vault, "passphrase").unwrap().len(), 1);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn advances_the_minimum_date_atomically_without_relaxing_it() {
        let path = std::env::temp_dir().join(format!(
            "ibkr-flex-min-date-{}-{}",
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
        let uuid = "550e8400-e29b-41d4-a716-446655440000";
        let mut configuration = config(uuid, Some("token"));
        configuration.query_ids.insert("trades".to_owned(), Some(2));
        apply(
            &vault,
            "passphrase",
            &[configuration],
            SynchronizationStrategy::Merge,
        )
        .unwrap();
        assert!(advance_query_min_date(&vault, "passphrase", uuid, "cash", "20261101").unwrap());
        assert_eq!(
            load(&vault, "passphrase").unwrap()[0]
                .query_min_dates
                .get("cash")
                .map(String::as_str),
            Some("20261101")
        );
        assert!(
            !load(&vault, "passphrase").unwrap()[0]
                .query_min_dates
                .contains_key("trades")
        );
        assert!(!advance_query_min_date(&vault, "passphrase", uuid, "cash", "20261001").unwrap());
        assert_eq!(
            load(&vault, "passphrase").unwrap()[0].flex_token.as_deref(),
            Some("token")
        );
        let _ = std::fs::remove_file(path);
    }
}
