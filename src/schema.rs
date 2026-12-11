use crate::Result;
use jiff::civil::Date;
use regex::Regex;
use serde::Deserialize;
use std::{fs, path::Path};

#[derive(Clone, Debug, Deserialize)]
pub struct Schema {
    pub version_number: String,
    pub(crate) sections: Vec<String>,
    pub(crate) columns: Vec<String>,
}

/// Loads every published schema version for one Flex Query type. Schema files
/// are immutable `v<positive integer>.json` files and are sorted numerically.
pub fn schemas_for_query(schema_dir: &Path, query_type: &str) -> Result<Vec<Schema>> {
    let type_dir = schema_dir.join(query_type);
    let entries = fs::read_dir(&type_dir)
        .map_err(|error| format!("Unable to read {}: {error}", type_dir.display()))?;
    let mut schemas = Vec::new();
    for entry in entries.filter_map(|entry| entry.ok()) {
        let path = entry.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("json") {
            continue;
        }
        let filename_version = version_from_filename(&path)?;
        let schema: Schema = read_json(&path)?;
        let version = numeric_version(&schema.version_number)?;
        if version != filename_version {
            return Err(format!(
                "Schema {} has version_number {} but its filename requires {}.",
                path.display(),
                schema.version_number,
                filename_version
            ));
        }
        if has_duplicates(&schema.columns) {
            return Err(format!(
                "Schema {} contains duplicate column names.",
                path.display()
            ));
        }
        schemas.push((version, schema));
    }
    if schemas.is_empty() {
        return Err(format!(
            "No schema version found in {}.",
            type_dir.display()
        ));
    }
    schemas.sort_by_key(|(version, _)| *version);
    if schemas.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(format!(
            "Duplicate schema version in {}.",
            type_dir.display()
        ));
    }
    Ok(schemas.into_iter().map(|(_, schema)| schema).collect())
}

/// The highest numeric published version is the recommended version for new
/// downloads. Validation of existing files still accepts every version.
pub fn recommended_schema(schema_dir: &Path, query_type: &str) -> Result<Schema> {
    Ok(schemas_for_query(schema_dir, query_type)?
        .into_iter()
        .last()
        .expect("schema list is non-empty"))
}

/// Compatibility API retained for callers that previously supplied a date.
/// Schema selection is deliberately independent from the accounting period.
pub fn schema_for_report(
    schema_dir: &Path,
    query_type: &str,
    _processing_date: Date,
) -> Result<Schema> {
    recommended_schema(schema_dir, query_type)
}

pub fn report_end_from_filename(file: &Path) -> Result<Date> {
    if file.extension().and_then(|extension| extension.to_str()) != Some("csv") {
        return Err("The CSV file must have a .csv extension.".to_owned());
    }
    let period = file
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or("The CSV file must contain a valid period.")?;
    let Some(end) = end_date_from_embedded_dates(period)? else {
        return Err("The CSV file must contain exactly two separated YYYYMMDD dates.".to_owned());
    };
    Ok(end)
}

fn version_from_filename(path: &Path) -> Result<u64> {
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .ok_or_else(|| format!("Invalid schema filename: {}.", path.display()))?;
    let value = stem.strip_prefix('v').ok_or_else(|| {
        format!(
            "Schema filename must be v<version>.json: {}.",
            path.display()
        )
    })?;
    numeric_version(value)
}

pub(crate) fn numeric_version(value: &str) -> Result<u64> {
    value
        .parse::<u64>()
        .ok()
        .filter(|version| *version > 0)
        .ok_or_else(|| "version_number must be a positive integer.".to_owned())
}

pub(crate) fn has_duplicates(values: &[String]) -> bool {
    let mut sorted = values.to_vec();
    sorted.sort();
    sorted.windows(2).any(|pair| pair[0] == pair[1])
}

pub(crate) fn read_json<T: for<'a> Deserialize<'a>>(path: impl AsRef<Path>) -> Result<T> {
    serde_json::from_slice(&fs::read(path).map_err(|error| error.to_string())?)
        .map_err(|error| error.to_string())
}

fn end_date_from_embedded_dates(filename: &str) -> Result<Option<Date>> {
    let regex = Regex::new(r"\d{8}").expect("constant date regex");
    let dates = regex
        .find_iter(filename)
        .filter(|item| {
            let bytes = filename.as_bytes();
            (item.start() == 0 || !bytes[item.start() - 1].is_ascii_digit())
                && (item.end() == bytes.len() || !bytes[item.end()].is_ascii_digit())
        })
        .collect::<Vec<_>>();
    if dates.is_empty() {
        return Ok(None);
    }
    if dates.len() != 2 || dates[0].end() == dates[1].start() {
        return Err("The CSV file must contain exactly two separated YYYYMMDD dates.".to_owned());
    }
    let parse = |value: &str| -> Result<Date> {
        format!("{}-{}-{}", &value[0..4], &value[4..6], &value[6..8])
            .parse()
            .map_err(|_| "The CSV file contains an invalid YYYYMMDD date.".to_owned())
    };
    let start = parse(dates[0].as_str())?;
    let end = parse(dates[1].as_str())?;
    if end < start {
        return Err("The CSV file end date must be on or after its start date.".to_owned());
    }
    Ok(Some(end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gets_the_end_date_from_generated_filename() {
        assert_eq!(
            report_end_from_filename(Path::new("flex.100000001.Cash.20250801.20250831.csv"))
                .unwrap(),
            "2025-08-31".parse::<Date>().unwrap()
        );
    }

    #[test]
    fn cash_v2_preserves_v1_and_inserts_dividend_type() {
        let schemas = schemas_for_query(Path::new("schemas/flex"), "cash").unwrap();
        let v1 = schemas
            .iter()
            .find(|schema| schema.version_number == "1")
            .unwrap();
        let v2 = schemas
            .iter()
            .find(|schema| schema.version_number == "2")
            .unwrap();
        assert_eq!(v1.columns.len(), 45);
        assert_eq!(v2.columns.len(), 46);
        assert_eq!(v2.columns[31], "Type");
        assert_eq!(v2.columns[32], "DividendType");
        assert_eq!(v2.columns[33], "TradeID");
    }
}
