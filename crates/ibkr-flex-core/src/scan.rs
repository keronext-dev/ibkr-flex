use crate::{FLEX_QUERY_TYPES, Result};
use csv::ReaderBuilder;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
};

/// Configures the physical CSV columns to scan for each supported Flex Query.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct ScanConfiguration {
    #[serde(default)]
    pub defaults: ScanFieldMapping,
    #[serde(default)]
    pub flex_queries: BTreeMap<String, ScanFieldMapping>,
}

/// Maps a semantic field name to its physical CSV column name.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct ScanFieldMapping {
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
}

/// Distinct non-empty values found for the configured semantic fields.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct ScanResult {
    pub flex_query: String,
    pub fields: BTreeMap<String, BTreeSet<String>>,
}

impl ScanResult {
    /// Combines results obtained from several CSV files of the same query type.
    pub fn merge(&mut self, other: Self) -> Result<()> {
        if self.flex_query != other.flex_query {
            return Err("Cannot merge scan results for different Flex Queries.".to_owned());
        }
        for (field, values) in other.fields {
            self.fields.entry(field).or_default().extend(values);
        }
        Ok(())
    }
}

/// Parses and validates a standalone scan configuration.
pub fn parse_scan_configuration(content: &str) -> Result<ScanConfiguration> {
    let configuration: ScanConfiguration = serde_yaml::from_str(content)
        .map_err(|error| format!("Invalid scan YAML configuration: {error}"))?;
    validate(&configuration)?;
    Ok(configuration)
}

/// Streams a Flex CSV and extracts distinct values for its effective field map.
pub fn scan_csv<R: Read>(
    configuration: &ScanConfiguration,
    flex_query: &str,
    reader: R,
) -> Result<ScanResult> {
    let fields = effective_fields(configuration, flex_query)?;
    let mut csv = ReaderBuilder::new().has_headers(true).from_reader(reader);
    let headers = csv
        .headers()
        .map_err(|error| format!("Could not read CSV headers: {error}"))?
        .clone();
    let indexes = fields
        .iter()
        .map(|(field, column)| {
            headers
                .iter()
                .position(|header| header == column)
                .map(|index| (field.clone(), index))
                .ok_or_else(|| {
                    format!("Scan for {flex_query} requires CSV column {column} for field {field}.")
                })
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    let mut result = ScanResult {
        flex_query: flex_query.to_owned(),
        fields: fields
            .keys()
            .map(|field| (field.clone(), BTreeSet::new()))
            .collect(),
    };
    for record in csv.records() {
        let record = record.map_err(|error| format!("Could not read CSV record: {error}"))?;
        for (field, index) in &indexes {
            let value = record.get(*index).unwrap_or_default().trim();
            if !value.is_empty() {
                result
                    .fields
                    .entry(field.clone())
                    .or_default()
                    .insert(value.to_owned());
            }
        }
    }
    Ok(result)
}

fn effective_fields(
    configuration: &ScanConfiguration,
    flex_query: &str,
) -> Result<BTreeMap<String, String>> {
    if !FLEX_QUERY_TYPES.contains(&flex_query) {
        return Err(format!("Unknown Flex Query type: {flex_query}."));
    }
    let mut fields = configuration.defaults.fields.clone();
    if let Some(mapping) = configuration.flex_queries.get(flex_query) {
        fields.extend(mapping.fields.clone());
    }
    if fields.is_empty() {
        return Err(format!("Scan for {flex_query} has no configured fields."));
    }
    Ok(fields)
}

fn validate(configuration: &ScanConfiguration) -> Result<()> {
    validate_mapping("defaults", &configuration.defaults)?;
    for (query, mapping) in &configuration.flex_queries {
        if !FLEX_QUERY_TYPES.contains(&query.as_str()) {
            return Err(format!("Unknown Flex Query type: {query}."));
        }
        validate_mapping(query, mapping)?;
    }
    Ok(())
}

fn validate_mapping(scope: &str, mapping: &ScanFieldMapping) -> Result<()> {
    for (field, column) in &mapping.fields {
        if field.is_empty()
            || field.len() > 64
            || !field
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        {
            return Err(format!("Invalid scan field {field:?} in {scope}."));
        }
        if column.trim().is_empty() {
            return Err(format!("Scan field {field} in {scope} has no CSV column."));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn given_defaults_and_an_override_when_scanning_then_all_effective_fields_are_retained() {
        let configuration = parse_scan_configuration(
            "defaults:\n  fields:\n    account: ClientAccountID\n    currency: Currency\nflex_queries:\n  trades:\n    fields:\n      account: AccountId\n      asset_class: AssetClass\n",
        )
        .unwrap();
        let result = scan_csv(
            &configuration,
            "trades",
            "AccountId,Currency,AssetClass\nU1,EUR,STK\nU2,EUR,\n".as_bytes(),
        )
        .unwrap();
        assert_eq!(
            result.fields["account"],
            BTreeSet::from(["U1".to_owned(), "U2".to_owned()])
        );
        assert_eq!(
            result.fields["currency"],
            BTreeSet::from(["EUR".to_owned()])
        );
        assert_eq!(
            result.fields["asset_class"],
            BTreeSet::from(["STK".to_owned()])
        );
    }

    #[test]
    fn given_a_missing_mapped_column_when_scanning_then_the_error_names_the_field_and_column() {
        let configuration =
            parse_scan_configuration("defaults:\n  fields:\n    account: ClientAccountID\n")
                .unwrap();
        assert_eq!(
            scan_csv(&configuration, "cash", "AccountId\nU1\n".as_bytes()).unwrap_err(),
            "Scan for cash requires CSV column ClientAccountID for field account."
        );
    }

    #[test]
    fn given_an_unknown_query_when_parsing_then_the_configuration_is_rejected() {
        assert_eq!(
            parse_scan_configuration(
                "flex_queries:\n  unknown:\n    fields:\n      account: Account\n"
            )
            .unwrap_err(),
            "Unknown Flex Query type: unknown."
        );
    }
}
