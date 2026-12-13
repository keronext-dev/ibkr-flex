use crate::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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
pub const COLLECTION_CONFIGURATION_COLUMNS: [&str; 9] = [
    "schema_version",
    "uuid",
    "portfolio",
    "portfolio_type",
    "min_date",
    "flex_token",
    "flex_query",
    "flex_query_id",
    "is_flex_token",
];

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CollectionConfiguration {
    pub uuid: String,
    #[serde(default)]
    pub source_filename: String,
    pub account: String,
    pub account_type: String,
    #[serde(default)]
    pub query_min_dates: BTreeMap<String, String>,
    pub flex_token: Option<String>,
    pub query_ids: BTreeMap<String, Option<u64>>,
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

/// Rejects ambiguities across a batch of source CSV files before the caller
/// prompts for secrets or mutates the store. A Flex Query ID identifies one
/// query globally; a portfolio/type pair must also have one definition.
pub fn validate_unique_flex_queries(configurations: &[CollectionConfiguration]) -> Result<()> {
    let mut identifiers = BTreeMap::<u64, (&str, &str, &str, &str)>::new();
    let mut names = BTreeMap::<(&str, &str), (&str, u64, &str)>::new();
    for configuration in configurations {
        for (query_type, query_id) in &configuration.query_ids {
            if let Some(query_id) = query_id
                && let Some((portfolio, kind, uuid, file)) = identifiers.insert(
                    *query_id,
                    (
                        &configuration.account,
                        query_type,
                        &configuration.uuid,
                        &configuration.source_filename,
                    ),
                )
            {
                return Err(format!(
                    "Duplicate Flex Query ID {query_id} in file {}: {}/{} ({}) conflicts with file {file}: {portfolio}/{kind} ({uuid}).",
                    configuration.source_filename,
                    configuration.account,
                    query_type,
                    configuration.uuid
                ));
            }
            if let Some((uuid, identifier, file)) = names.insert(
                (&configuration.account, query_type),
                (
                    &configuration.uuid,
                    query_id.unwrap_or_default(),
                    &configuration.source_filename,
                ),
            ) {
                return Err(format!(
                    "Duplicate Flex Query definition {}/{} in file {}: {} ({}) conflicts with file {file}: {uuid} ({identifier}).",
                    configuration.account,
                    query_type,
                    configuration.source_filename,
                    configuration.uuid,
                    query_id
                        .map(|value| value.to_string())
                        .unwrap_or_else(|| "no ID".to_owned())
                ));
            }
        }
    }
    Ok(())
}

/// Rejects two distinct portfolio UUIDs whose names differ only by case or
/// surrounding whitespace. The UUID remains the technical identifier, while
/// the name is a user-facing key that must be unambiguous for later Keronext
/// registration and export workflows.
pub fn validate_unique_portfolio_names(configurations: &[CollectionConfiguration]) -> Result<()> {
    let mut names = BTreeMap::<String, (&str, &str)>::new();
    for configuration in configurations {
        let normalized = configuration.account.trim().to_lowercase();
        if let Some((uuid, name)) =
            names.insert(normalized, (&configuration.uuid, &configuration.account))
            && uuid != configuration.uuid
        {
            return Err(format!(
                "Duplicate portfolio name (case-insensitive): {} ({}) conflicts with {name} ({uuid}).",
                configuration.account, configuration.uuid
            ));
        }
    }
    Ok(())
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
            return Err(format!("Duplicate UUID: {}.", configuration.uuid));
        }
    }
    Ok(result)
}
fn same_configuration(a: &CollectionConfiguration, b: &CollectionConfiguration) -> bool {
    a.uuid == b.uuid
        && a.source_filename == b.source_filename
        && a.account == b.account
        && a.account_type == b.account_type
        && a.query_min_dates == b.query_min_dates
        && a.query_ids == b.query_ids
}

pub fn parse_collection_configurations(content: &str) -> Result<Vec<CollectionConfiguration>> {
    let mut reader = csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .from_reader(content.as_bytes());
    let header = reader
        .headers()
        .map_err(|error| format!("Invalid configuration CSV: {error}"))?
        .clone();
    let expected = COLLECTION_CONFIGURATION_COLUMNS.as_slice();
    let legacy_expected = [
        "schema_version",
        "uuid",
        "portfolio",
        "portfolio_type",
        "min_date",
        "flex_token",
        "flex_query",
        "api_key",
        "is_flex_token",
    ];
    let legacy_api_key_status = [
        "schema_version",
        "uuid",
        "portfolio",
        "portfolio_type",
        "flex_token",
        "flex_query",
        "api_key",
        "is_api_key",
    ];
    let legacy_without_min_date = [
        "schema_version",
        "uuid",
        "portfolio",
        "portfolio_type",
        "flex_token",
        "flex_query",
        "api_key",
        "is_flex_token",
    ];
    let legacy_without_min_date_or_status = [
        "schema_version",
        "uuid",
        "portfolio",
        "portfolio_type",
        "flex_token",
        "flex_query",
        "api_key",
    ];
    if header.iter().collect::<Vec<_>>() != expected
        && header.iter().collect::<Vec<_>>() != legacy_expected
        && header.iter().collect::<Vec<_>>() != legacy_api_key_status
        && header.iter().collect::<Vec<_>>() != legacy_without_min_date
        && header.iter().collect::<Vec<_>>() != legacy_without_min_date_or_status
        && header.iter().collect::<Vec<_>>() != expected[..8]
    {
        return Err("Configuration CSV columns do not match schema v1.".to_owned());
    }
    let mut configurations = BTreeMap::new();
    for (row, record) in reader.records().enumerate() {
        let record = record.map_err(|error| format!("Invalid row {}: {error}", row + 2))?;
        let value = |name: &str| {
            header
                .iter()
                .position(|column| column == name)
                .and_then(|position| record.get(position))
                .unwrap_or("")
                .trim()
        };
        let uuid = value("uuid").to_owned();
        if value("schema_version") != "1" {
            return Err(format!("Row {}: schema_version must be 1.", row + 2));
        }
        if !is_uuid(&uuid) {
            return Err(format!("Row {}: invalid uuid.", row + 2));
        }
        let portfolio_type = value("portfolio_type").to_owned();
        if !matches!(portfolio_type.as_str(), "live" | "paper") {
            return Err(format!(
                "Row {}: portfolio_type must be live or paper.",
                row + 2
            ));
        }
        if value("portfolio").is_empty() {
            return Err(format!("Row {}: portfolio is required.", row + 2));
        }
        let min_date = (!value("min_date").is_empty()).then(|| value("min_date").to_owned());
        if min_date
            .as_deref()
            .is_some_and(|value| !is_valid_compact_date(value))
        {
            return Err(format!(
                "Row {}: min_date must be a valid YYYYMMDD date.",
                row + 2
            ));
        }
        let query = value("flex_query");
        if !FLEX_QUERY_TYPES.contains(&query) {
            return Err(format!("Row {}: unknown Flex Query: {query}.", row + 2));
        }
        let query_id_column = if header.iter().any(|column| column == "flex_query_id") {
            "flex_query_id"
        } else {
            "api_key"
        };
        let query_id = (!value(query_id_column).is_empty())
            .then(|| value(query_id_column).parse::<u64>())
            .transpose()
            .map_err(|_| {
                format!(
                    "Row {}: flex_query_id must be a positive Flex Query ID.",
                    row + 2
                )
            })?;
        if query_id == Some(0) {
            return Err(format!(
                "Row {}: flex_query_id must be a positive Flex Query ID.",
                row + 2
            ));
        }
        let token = (!value("flex_token").is_empty()).then(|| value("flex_token").to_owned());
        let token_status = value("is_flex_token");
        if !token_status.is_empty() && !matches!(token_status, "yes" | "no") {
            return Err(format!("Row {}: is_flex_token must be yes or no.", row + 2));
        }
        if token.is_some() && token_status == "no" {
            return Err(format!(
                "Row {}: is_flex_token cannot be no when flex_token is supplied.",
                row + 2
            ));
        }
        let entry = configurations
            .entry(uuid.clone())
            .or_insert_with(|| CollectionConfiguration {
                uuid,
                source_filename: String::new(),
                account: value("portfolio").to_owned(),
                account_type: portfolio_type.clone(),
                query_min_dates: BTreeMap::new(),
                flex_token: token.clone(),
                query_ids: BTreeMap::new(),
            });
        if entry.account != value("portfolio")
            || entry.account_type != portfolio_type
            || entry.flex_token != token
        {
            return Err(format!(
                "Row {}: configuration metadata differs for UUID.",
                row + 2
            ));
        }
        if entry.query_ids.insert(query.to_owned(), query_id).is_some() {
            return Err(format!("Row {}: duplicate Flex Query for UUID.", row + 2));
        }
        if let Some(min_date) = min_date {
            entry.query_min_dates.insert(query.to_owned(), min_date);
        }
    }
    let configurations = configurations.into_values().collect::<Vec<_>>();
    validate_unique_portfolio_names(&configurations)?;
    Ok(configurations)
}

pub fn export_collection_configurations(
    configurations: &[CollectionConfiguration],
) -> Result<String> {
    export_collection_configurations_with_flex_tokens(configurations, false)
}

/// Exports the normalized CSV. The caller must explicitly opt in before Flex
/// tokens are written; API keys are always included.
pub fn export_collection_configurations_with_flex_tokens(
    configurations: &[CollectionConfiguration],
    include_flex_tokens: bool,
) -> Result<String> {
    let mut writer = csv::Writer::from_writer(Vec::new());
    writer
        .write_record(COLLECTION_CONFIGURATION_COLUMNS)
        .map_err(|error| error.to_string())?;
    for configuration in configurations {
        for (query, id) in &configuration.query_ids {
            let flex_token = if include_flex_tokens {
                configuration.flex_token.as_deref().unwrap_or_default()
            } else {
                ""
            };
            let token_status = if configuration.flex_token.is_some() {
                "yes"
            } else {
                "no"
            };
            writer
                .write_record([
                    "1",
                    &configuration.uuid,
                    &configuration.account,
                    &configuration.account_type,
                    configuration
                        .query_min_dates
                        .get(query)
                        .map(String::as_str)
                        .unwrap_or_default(),
                    flex_token,
                    query,
                    &id.map(|value| value.to_string()).unwrap_or_default(),
                    token_status,
                ])
                .map_err(|error| error.to_string())?;
        }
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

fn is_valid_compact_date(value: &str) -> bool {
    if value.len() != 8 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let year = value[0..4].parse::<u32>().expect("digits");
    let month = value[4..6].parse::<u32>().expect("digits");
    let day = value[6..8].parse::<u32>().expect("digits");
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => return false,
    };
    day >= 1 && day <= days
}

#[cfg(test)]
mod tests {
    use super::*;
    const HEADER: &str = "schema_version,uuid,portfolio,portfolio_type,flex_token,flex_query,flex_query_id,is_flex_token";
    const LEGACY_HEADER: &str =
        "schema_version,uuid,portfolio,portfolio_type,flex_token,flex_query,api_key";
    #[test]
    fn parses_a_configuration_with_an_optional_token() {
        let rows = format!(
            "{LEGACY_HEADER}\n1,550e8400-e29b-41d4-a716-446655440000,Demo,live,,cash,10\n1,550e8400-e29b-41d4-a716-446655440000,Demo,live,,trades,20"
        );
        let configuration = parse_collection_configurations(&rows)
            .unwrap()
            .pop()
            .unwrap();
        assert!(configuration.flex_token.is_none());
        assert_eq!(configuration.query_ids["trades"], Some(20));
    }

    #[test]
    fn accepts_the_legacy_api_key_column_as_a_flex_query_id() {
        let header = "schema_version,uuid,portfolio,portfolio_type,min_date,flex_token,flex_query,api_key,is_flex_token";
        let row = "1,550e8400-e29b-41d4-a716-446655440000,Demo,live,,,cash,10,no";

        let configuration = parse_collection_configurations(&format!("{header}\n{row}"))
            .unwrap()
            .pop()
            .unwrap();

        assert_eq!(configuration.query_ids["cash"], Some(10));
    }
    #[test]
    fn preserves_and_validates_the_optional_minimum_date() {
        let header = "schema_version,uuid,portfolio,portfolio_type,min_date,flex_token,flex_query,flex_query_id,is_flex_token";
        let row = "1,550e8400-e29b-41d4-a716-446655440000,Demo,live,20260228,,cash,10,no";
        let configuration = parse_collection_configurations(&format!("{header}\n{row}"))
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(
            configuration
                .query_min_dates
                .get("cash")
                .map(String::as_str),
            Some("20260228")
        );
        assert!(
            parse_collection_configurations(&format!(
                "{header}\n{}",
                row.replace("20260228", "20260230")
            ))
            .is_err()
        );
    }
    #[test]
    fn refuses_invalid_account_type_and_duplicate_uuid() {
        let row = "1,550e8400-e29b-41d4-a716-446655440000,Demo,test,,cash,10";
        assert!(parse_collection_configurations(&format!("{HEADER}\n{row}")).is_err());
        let valid = row.replace(",test,", ",paper,");
        assert!(parse_collection_configurations(&format!("{HEADER}\n{valid}\n{valid}")).is_err());
    }
    #[test]
    fn refuses_an_unknown_schema_version() {
        let row = "2,550e8400-e29b-41d4-a716-446655440000,Demo,paper,,cash,10";
        assert!(parse_collection_configurations(&format!("{HEADER}\n{row}")).is_err());
    }
    #[test]
    fn export_omits_a_token_by_default_but_keeps_its_status() {
        let csv = export_collection_configurations(&[CollectionConfiguration {
            uuid: "550e8400-e29b-41d4-a716-446655440000".to_owned(),
            source_filename: "demo.csv".to_owned(),
            account: "Demo".to_owned(),
            account_type: "paper".to_owned(),
            query_min_dates: BTreeMap::new(),
            flex_token: Some("never-export".to_owned()),
            query_ids: BTreeMap::from([("cash".to_owned(), Some(10))]),
        }])
        .unwrap();
        assert!(!csv.contains("never-export"));
        assert!(csv.ends_with(",cash,10,yes\n"));
    }
    #[test]
    fn export_can_include_a_flex_token() {
        let csv = export_collection_configurations_with_flex_tokens(
            &[CollectionConfiguration {
                uuid: "550e8400-e29b-41d4-a716-446655440000".to_owned(),
                source_filename: "demo.csv".to_owned(),
                account: "Demo".to_owned(),
                account_type: "paper".to_owned(),
                query_min_dates: BTreeMap::new(),
                flex_token: Some("token-to-export".to_owned()),
                query_ids: BTreeMap::from([("cash".to_owned(), Some(10))]),
            }],
            true,
        )
        .unwrap();
        assert!(csv.contains("token-to-export"));
        assert!(csv.ends_with(",cash,10,yes\n"));
    }
    #[test]
    fn previews_replace_without_deleting_a_token_from_an_empty_cell() {
        let current = CollectionConfiguration {
            uuid: "550e8400-e29b-41d4-a716-446655440000".to_owned(),
            source_filename: "demo.csv".to_owned(),
            account: "One".to_owned(),
            account_type: "live".to_owned(),
            query_min_dates: BTreeMap::new(),
            flex_token: Some("same".to_owned()),
            query_ids: BTreeMap::from([("cash".to_owned(), Some(1))]),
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

    #[test]
    fn rejects_duplicate_query_ids_and_account_query_definitions_across_files() {
        let base = CollectionConfiguration {
            uuid: "550e8400-e29b-41d4-a716-446655440000".to_owned(),
            source_filename: "one.csv".to_owned(),
            account: "Demo".to_owned(),
            account_type: "live".to_owned(),
            query_min_dates: BTreeMap::new(),
            flex_token: None,
            query_ids: BTreeMap::from([("cash".to_owned(), Some(10))]),
        };
        let same_id = CollectionConfiguration {
            uuid: "650e8400-e29b-41d4-a716-446655440000".to_owned(),
            source_filename: "two.csv".to_owned(),
            account: "Other".to_owned(),
            query_ids: BTreeMap::from([("trades".to_owned(), Some(10))]),
            ..base.clone()
        };
        assert!(validate_unique_flex_queries(&[base.clone(), same_id]).is_err());
        let same_name = CollectionConfiguration {
            uuid: "650e8400-e29b-41d4-a716-446655440000".to_owned(),
            source_filename: "two.csv".to_owned(),
            query_ids: BTreeMap::from([("cash".to_owned(), Some(11))]),
            ..base.clone()
        };
        assert!(validate_unique_flex_queries(&[base, same_name]).is_err());
    }

    #[test]
    fn rejects_portfolio_names_that_differ_only_by_case() {
        let first = CollectionConfiguration {
            uuid: "550e8400-e29b-41d4-a716-446655440000".to_owned(),
            source_filename: "one.csv".to_owned(),
            account: "Accounting.CTO".to_owned(),
            account_type: "live".to_owned(),
            query_min_dates: BTreeMap::new(),
            flex_token: None,
            query_ids: BTreeMap::from([("cash".to_owned(), Some(10))]),
        };
        let second = CollectionConfiguration {
            uuid: "650e8400-e29b-41d4-a716-446655440000".to_owned(),
            source_filename: "two.csv".to_owned(),
            account: "  accounting.cto  ".to_owned(),
            query_ids: BTreeMap::from([("trades".to_owned(), Some(20))]),
            ..first.clone()
        };

        assert!(validate_unique_portfolio_names(&[first, second]).is_err());
    }
}
