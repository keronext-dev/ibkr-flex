use crate::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const FLEX_QUERY_TYPES: [&str; 9] = [
    "cash",
    "dividends_accruals",
    "interest_accruals",
    "lent",
    "nav_base",
    "options_paid",
    "pnl",
    "st_of_funds",
    "trades",
];
pub const COLLECTION_CONFIGURATION_COLUMNS: [&str; 16] = [
    "schema_version",
    "uuid",
    "ibkr_login",
    "environment",
    "ibkr_account_id",
    "portfolio_name",
    "flex_token",
    "flex_query_cash_id",
    "flex_query_dividends_accruals_id",
    "flex_query_interest_accruals_id",
    "flex_query_lent_id",
    "flex_query_nav_base_id",
    "flex_query_options_paid_id",
    "flex_query_pnl_id",
    "flex_query_st_of_funds_id",
    "flex_query_trades_id",
];

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CollectionConfiguration {
    pub uuid: String,
    pub ibkr_login: String,
    pub environment: String,
    pub ibkr_account_id: String,
    pub portfolio_name: String,
    pub flex_token: Option<String>,
    pub query_ids: BTreeMap<String, u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SynchronizationStrategy {
    Merge,
    Replace,
}

#[derive(Debug, Eq, PartialEq)]
pub struct SynchronizationPreview {
    pub creations: Vec<String>,
    pub modifications: Vec<String>,
    pub deletions: Vec<String>,
    pub unchanged: Vec<String>,
    pub missing_tokens: Vec<String>,
    pub modified_tokens: Vec<String>,
}

pub fn preview_synchronization(
    existing: &[CollectionConfiguration],
    imported: &[CollectionConfiguration],
    strategy: SynchronizationStrategy,
) -> Result<SynchronizationPreview> {
    let existing = index_by_uuid(existing)?;
    let imported = index_by_uuid(imported)?;
    let mut preview = SynchronizationPreview {
        creations: vec![],
        modifications: vec![],
        deletions: vec![],
        unchanged: vec![],
        missing_tokens: vec![],
        modified_tokens: vec![],
    };
    for (uuid, configuration) in &imported {
        match existing.get(uuid) {
            None => {
                preview.creations.push(uuid.clone());
                if configuration.flex_token.is_none() {
                    preview.missing_tokens.push(uuid.clone());
                }
            }
            Some(current) => {
                if same_configuration(current, configuration) {
                    preview.unchanged.push(uuid.clone());
                } else {
                    preview.modifications.push(uuid.clone());
                }
                match (&current.flex_token, &configuration.flex_token) {
                    (None, None) => preview.missing_tokens.push(uuid.clone()),
                    (Some(a), Some(b)) if a != b => preview.modified_tokens.push(uuid.clone()),
                    _ => {}
                }
            }
        }
    }
    if strategy == SynchronizationStrategy::Replace {
        preview.deletions = existing
            .keys()
            .filter(|uuid| !imported.contains_key(*uuid))
            .cloned()
            .collect();
    }
    Ok(preview)
}

fn index_by_uuid(
    configurations: &[CollectionConfiguration],
) -> Result<BTreeMap<String, &CollectionConfiguration>> {
    let mut result = BTreeMap::new();
    for configuration in configurations {
        if result
            .insert(configuration.uuid.clone(), configuration)
            .is_some()
        {
            return Err(format!("UUID dupliqué : {}.", configuration.uuid));
        }
    }
    Ok(result)
}
fn same_configuration(a: &CollectionConfiguration, b: &CollectionConfiguration) -> bool {
    a.uuid == b.uuid
        && a.ibkr_login == b.ibkr_login
        && a.environment == b.environment
        && a.ibkr_account_id == b.ibkr_account_id
        && a.portfolio_name == b.portfolio_name
        && a.query_ids == b.query_ids
}

pub fn parse_collection_configurations(content: &str) -> Result<Vec<CollectionConfiguration>> {
    let mut reader = csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .from_reader(content.as_bytes());
    let header = reader
        .headers()
        .map_err(|error| format!("CSV de configuration invalide : {error}"))?;
    if header.iter().collect::<Vec<_>>() != COLLECTION_CONFIGURATION_COLUMNS {
        return Err(
            "Les colonnes du CSV de configuration ne correspondent pas au schéma v1.".to_owned(),
        );
    }
    let mut uuids = BTreeSet::new();
    reader
        .records()
        .enumerate()
        .map(|(row, record)| {
            let record = record.map_err(|error| format!("Ligne {} invalide : {error}", row + 2))?;
            let value = |name: &str| {
                record
                    .get(
                        COLLECTION_CONFIGURATION_COLUMNS
                            .iter()
                            .position(|column| *column == name)
                            .expect("known column"),
                    )
                    .unwrap_or("")
                    .trim()
            };
            let uuid = value("uuid").to_owned();
            if value("schema_version") != "1" {
                return Err(format!("Ligne {} : schema_version doit être 1.", row + 2));
            }
            if !is_uuid(&uuid) {
                return Err(format!("Ligne {} : uuid invalide.", row + 2));
            }
            if !uuids.insert(uuid.clone()) {
                return Err(format!("Ligne {} : uuid dupliqué.", row + 2));
            }
            let environment = value("environment").to_owned();
            if !matches!(environment.as_str(), "production" | "paper") {
                return Err(format!(
                    "Ligne {} : environment doit être production ou paper.",
                    row + 2
                ));
            }
            for column in ["ibkr_login", "ibkr_account_id", "portfolio_name"] {
                if value(column).is_empty() {
                    return Err(format!("Ligne {} : {column} est requis.", row + 2));
                }
            }
            let mut query_ids = BTreeMap::new();
            for query_type in FLEX_QUERY_TYPES {
                let column = format!("flex_query_{query_type}_id");
                let raw = value(&column);
                if !raw.is_empty() {
                    query_ids.insert(
                        query_type.to_owned(),
                        raw.parse().map_err(|_| {
                            format!("Ligne {} : {column} doit être un entier positif.", row + 2)
                        })?,
                    );
                }
            }
            if query_ids.is_empty() || query_ids.values().any(|id| *id == 0) {
                return Err(format!(
                    "Ligne {} : au moins une Flex Query positive est requise.",
                    row + 2
                ));
            }
            Ok(CollectionConfiguration {
                uuid,
                ibkr_login: value("ibkr_login").to_owned(),
                environment,
                ibkr_account_id: value("ibkr_account_id").to_owned(),
                portfolio_name: value("portfolio_name").to_owned(),
                flex_token: (!value("flex_token").is_empty())
                    .then(|| value("flex_token").to_owned()),
                query_ids,
            })
        })
        .collect()
}

pub fn export_collection_configurations(
    configurations: &[CollectionConfiguration],
) -> Result<String> {
    let mut writer = csv::Writer::from_writer(Vec::new());
    writer
        .write_record(COLLECTION_CONFIGURATION_COLUMNS)
        .map_err(|error| error.to_string())?;
    for configuration in configurations {
        let mut row = vec![
            "1".to_owned(),
            configuration.uuid.clone(),
            configuration.ibkr_login.clone(),
            configuration.environment.clone(),
            configuration.ibkr_account_id.clone(),
            configuration.portfolio_name.clone(),
            String::new(),
        ];
        for query_type in FLEX_QUERY_TYPES {
            row.push(
                configuration
                    .query_ids
                    .get(query_type)
                    .map(ToString::to_string)
                    .unwrap_or_default(),
            );
        }
        writer
            .write_record(row)
            .map_err(|error| error.to_string())?;
    }
    String::from_utf8(writer.into_inner().map_err(|error| error.to_string())?)
        .map_err(|error| error.to_string())
}

fn is_uuid(value: &str) -> bool {
    [8, 13, 18, 23]
        .iter()
        .all(|index| value.as_bytes().get(*index) == Some(&b'-'))
        && value.len() == 36
        && value
            .bytes()
            .enumerate()
            .all(|(index, byte)| [8, 13, 18, 23].contains(&index) || byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;
    const HEADER: &str = "schema_version,uuid,ibkr_login,environment,ibkr_account_id,portfolio_name,flex_token,flex_query_cash_id,flex_query_dividends_accruals_id,flex_query_interest_accruals_id,flex_query_lent_id,flex_query_nav_base_id,flex_query_options_paid_id,flex_query_pnl_id,flex_query_st_of_funds_id,flex_query_trades_id";
    #[test]
    fn parses_a_configuration_with_an_optional_token() {
        let rows = format!(
            "{HEADER}\n1,550e8400-e29b-41d4-a716-446655440000,alice,production,U123,Demo,,10,,,,,,,,20"
        );
        let configuration = parse_collection_configurations(&rows)
            .unwrap()
            .pop()
            .unwrap();
        assert!(configuration.flex_token.is_none());
        assert_eq!(configuration.query_ids["trades"], 20);
    }
    #[test]
    fn refuses_invalid_environment_and_duplicate_uuid() {
        let row = "1,550e8400-e29b-41d4-a716-446655440000,alice,test,U123,Demo,,10,,,,,,,,";
        assert!(parse_collection_configurations(&format!("{HEADER}\n{row}")).is_err());
        let valid = row.replace(",test,", ",paper,");
        assert!(parse_collection_configurations(&format!("{HEADER}\n{valid}\n{valid}")).is_err());
    }
    #[test]
    fn refuses_an_unknown_schema_version() {
        let row = "2,550e8400-e29b-41d4-a716-446655440000,alice,paper,U123,Demo,,10,,,,,,,,";
        assert!(parse_collection_configurations(&format!("{HEADER}\n{row}")).is_err());
    }
    #[test]
    fn export_never_contains_a_token() {
        let csv = export_collection_configurations(&[CollectionConfiguration {
            uuid: "550e8400-e29b-41d4-a716-446655440000".to_owned(),
            ibkr_login: "alice".to_owned(),
            environment: "paper".to_owned(),
            ibkr_account_id: "U123".to_owned(),
            portfolio_name: "Demo".to_owned(),
            flex_token: Some("never-export".to_owned()),
            query_ids: BTreeMap::from([("cash".to_owned(), 10)]),
        }])
        .unwrap();
        assert!(!csv.contains("never-export"));
    }
    #[test]
    fn previews_replace_without_deleting_a_token_from_an_empty_cell() {
        let current = CollectionConfiguration {
            uuid: "550e8400-e29b-41d4-a716-446655440000".to_owned(),
            ibkr_login: "alice".to_owned(),
            environment: "production".to_owned(),
            ibkr_account_id: "U1".to_owned(),
            portfolio_name: "One".to_owned(),
            flex_token: Some("same".to_owned()),
            query_ids: BTreeMap::from([("cash".to_owned(), 1)]),
        };
        let imported = CollectionConfiguration {
            flex_token: None,
            ..current.clone()
        };
        let preview =
            preview_synchronization(&[current], &[imported], SynchronizationStrategy::Replace)
                .unwrap();
        assert_eq!(preview.unchanged.len(), 1);
        assert!(preview.modified_tokens.is_empty());
        assert!(preview.deletions.is_empty());
    }
}
