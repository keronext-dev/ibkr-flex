use crate::{
    Result,
    schema::{Schema, has_duplicates, recommended_schema, schemas_for_query},
};
use std::{fs, path::Path};

#[derive(Debug)]
pub struct ValidationResult {
    pub schema_version: String,
    pub recommended_schema_version: String,
    pub data_rows: usize,
    pub strict_columns: bool,
}

/// Validates content without deriving a schema version from the filename or
/// accounting period. Existing filenames are left untouched.
pub fn validate_csv(file: &Path, schema_dir: &Path, query_type: &str) -> Result<ValidationResult> {
    validate_csv_content(file, schema_dir, query_type)
}

pub fn validate_csv_content(
    file: &Path,
    schema_dir: &Path,
    query_type: &str,
) -> Result<ValidationResult> {
    let content = fs::read(file).map_err(|error| error.to_string())?;
    validate_csv_bytes(&content, schema_dir, query_type)
}

pub fn validate_csv_bytes(
    content: &[u8],
    schema_dir: &Path,
    query_type: &str,
) -> Result<ValidationResult> {
    let schemas = schemas_for_query(schema_dir, query_type)?;
    let recommended = recommended_schema(schema_dir, query_type)?;
    let flat_report = schemas.iter().all(|schema| schema.sections.is_empty());
    if !flat_report && schemas.iter().any(|schema| schema.sections.is_empty()) {
        return Err(format!(
            "Schemas for {query_type} disagree on report structure."
        ));
    }
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(content);
    let mut schema: Option<&Schema> = None;
    let mut header_seen = false;
    let mut data_rows = 0usize;
    let mut section_found = false;

    for (record_index, record) in reader.records().enumerate() {
        let record = record.map_err(|error| format!("Invalid CSV: {error}"))?;
        let header = if flat_report && record_index == 0 {
            Some(normalize_header(record.iter().collect()))
        } else if !flat_report {
            let section = record
                .get(0)
                .unwrap_or("")
                .trim_start_matches('\u{feff}')
                .to_ascii_lowercase();
            if schemas.iter().any(|candidate| {
                candidate
                    .sections
                    .iter()
                    .any(|expected| section.contains(&expected.to_ascii_lowercase()))
            }) {
                section_found = true;
                (record.get(1) == Some("Header"))
                    .then(|| normalize_header(record.iter().skip(2).collect()))
            } else {
                None
            }
        } else {
            None
        };

        if let Some(header) = header {
            if header_seen {
                continue;
            }
            if has_duplicates(&header) {
                return Err("CSV header contains duplicate column names.".to_owned());
            }
            schema = schemas.iter().find(|candidate| candidate.columns == header);
            if schema.is_none() {
                return Err(header_mismatch_error(&recommended.columns, &header));
            }
            header_seen = true;
            continue;
        }

        if flat_report && record_index > 0 {
            let schema = schema.as_ref().ok_or("CSV header is missing.")?;
            if !schema.columns.is_empty() && record.len() != schema.columns.len() {
                return Err(format!(
                    "CSV data row {} has {} columns; the header requires {}.",
                    record_index + 1,
                    record.len(),
                    schema.columns.len()
                ));
            }
            data_rows += 1;
        } else if !flat_report && record.get(1) == Some("Data") {
            data_rows += 1;
        }
    }

    if !flat_report && !section_found {
        return Err(format!(
            "The CSV does not match the {query_type} schema: expected section is missing."
        ));
    }
    let schema = schema
        .ok_or_else(|| format!("The CSV does not match any known {query_type} schema version."))?;
    Ok(ValidationResult {
        schema_version: schema.version_number.clone(),
        recommended_schema_version: recommended.version_number,
        data_rows,
        strict_columns: !schema.columns.is_empty(),
    })
}

fn normalize_header(values: Vec<&str>) -> Vec<String> {
    values
        .into_iter()
        .enumerate()
        .map(|(index, value)| {
            if index == 0 {
                value.trim_start_matches('\u{feff}').to_owned()
            } else {
                value.to_owned()
            }
        })
        .collect()
}

fn header_mismatch_error(expected: &[String], actual: &[String]) -> String {
    let first_difference = expected
        .iter()
        .zip(actual.iter())
        .position(|(expected, actual)| expected != actual)
        .unwrap_or_else(|| expected.len().min(actual.len()));
    let expected_column = expected
        .get(first_difference)
        .map(String::as_str)
        .unwrap_or("<none>");
    let actual_column = actual
        .get(first_difference)
        .map(String::as_str)
        .unwrap_or("<missing>");
    format!(
        "CSV header does not match any known schema version: recommended version expects {} columns, found {}; column {} expected '{expected_column}' but found '{actual_column}'.",
        expected.len(),
        actual.len(),
        first_difference + 1
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn schema_directory() -> std::path::PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "ibkr-flex-schema-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("current time")
                .as_nanos()
        ));
        let cash = directory.join("cash");
        fs::create_dir_all(&cash).expect("create schema directory");
        fs::write(
            cash.join("v1.json"),
            r#"{"version_number":"1","sections":[],"columns":["A","B"]}"#,
        )
        .expect("write v1");
        fs::write(
            cash.join("v2.json"),
            r#"{"version_number":"2","sections":[],"columns":["A","DividendType","B"]}"#,
        )
        .expect("write v2");
        fs::write(
            cash.join("v10.json"),
            r#"{"version_number":"10","sections":[],"columns":["A","Latest"]}"#,
        )
        .expect("write v10");
        directory
    }

    #[test]
    fn accepts_cash_v1_and_v2_and_detects_their_versions() {
        let directory = schema_directory();
        let v1 = validate_csv_bytes(b"A,B\n1,2\n", &directory, "cash").unwrap();
        let v2 =
            validate_csv_bytes(b"A,DividendType,B\n1,ordinary,2\n", &directory, "cash").unwrap();
        assert_eq!(v1.schema_version, "1");
        assert_eq!(v2.schema_version, "2");
        assert_eq!(v1.recommended_schema_version, "10");
        std::fs::remove_dir_all(directory).expect("remove schema directory");
    }

    #[test]
    fn uses_numeric_highest_schema_version_and_rejects_invalid_headers() {
        let directory = schema_directory();
        let latest = recommended_schema(&directory, "cash").unwrap();
        assert_eq!(latest.version_number, "10");
        assert!(
            validate_csv_bytes(b"A,Unknown\n1,2\n", &directory, "cash")
                .unwrap_err()
                .contains("does not match any known schema version")
        );
        assert_eq!(
            validate_csv_bytes(b"A,A\n1,2\n", &directory, "cash").unwrap_err(),
            "CSV header contains duplicate column names."
        );
        assert!(
            validate_csv_bytes(b"A,B\n1\n", &directory, "cash")
                .unwrap_err()
                .contains("CSV data row 2 has 1 columns; the header requires 2.")
        );
        std::fs::remove_dir_all(directory).expect("remove schema directory");
    }

    #[test]
    fn schema_version_is_independent_from_the_report_filename() {
        let directory = schema_directory();
        let first = directory.join("old-name.csv");
        let second = directory.join("flex.100000001.Cash.20200101.20200131.csv");
        fs::write(&first, "A,B\n1,2\n").unwrap();
        fs::write(&second, "A,B\n1,2\n").unwrap();
        assert_eq!(
            validate_csv(&first, &directory, "cash")
                .unwrap()
                .schema_version,
            "1"
        );
        assert_eq!(
            validate_csv(&second, &directory, "cash")
                .unwrap()
                .schema_version,
            "1"
        );
        assert_eq!(fs::read_to_string(&first).unwrap(), "A,B\n1,2\n");
        std::fs::remove_dir_all(directory).expect("remove schema directory");
    }
}
