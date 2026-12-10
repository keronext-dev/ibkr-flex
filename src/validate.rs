use crate::{
    Result,
    schema::{report_end_from_filename, schema_for_report},
};
use jiff::{Timestamp, tz::TimeZone};
use std::{fs, path::Path};

#[derive(Debug)]
pub struct ValidationResult {
    pub schema_version: String,
    pub data_rows: usize,
    pub strict_columns: bool,
}

pub fn validate_csv(file: &Path, schema_dir: &Path, query_type: &str) -> Result<ValidationResult> {
    // Le nom du fichier indique la période couverte par le rapport, mais la
    // version du schéma dépend de la date à laquelle il est traité.
    let _ = report_end_from_filename(file)?;
    validate_csv_content(file, schema_dir, query_type)
}

/// Validates CSV contents independently from the filename. Workspace inventory
/// uses this after it has recognized the reporting month from a user filename.
pub fn validate_csv_content(
    file: &Path,
    schema_dir: &Path,
    query_type: &str,
) -> Result<ValidationResult> {
    let content = fs::read(file).map_err(|error| error.to_string())?;
    validate_csv_bytes(&content, schema_dir, query_type)
}

/// Validates report bytes before they are persisted by a downloader.
pub fn validate_csv_bytes(
    content: &[u8],
    schema_dir: &Path,
    query_type: &str,
) -> Result<ValidationResult> {
    let processing_date = Timestamp::now().to_zoned_datetime(TimeZone::UTC).date();
    let schema = schema_for_report(schema_dir, query_type, processing_date)?;
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(content);
    let mut header: Option<Vec<String>> = None;
    let mut data_rows = 0usize;
    let mut section_found = false;
    let flat_report = schema.sections.is_empty();
    let strict_columns = !schema.columns.is_empty();

    for (record_index, record) in reader.records().enumerate() {
        let record = record.map_err(|error| format!("Invalid CSV: {error}"))?;
        if flat_report {
            if record_index == 0 {
                header = Some(
                    record
                        .iter()
                        .enumerate()
                        .map(|(index, value)| {
                            if index == 0 {
                                value.trim_start_matches('\u{feff}').to_owned()
                            } else {
                                value.to_owned()
                            }
                        })
                        .collect(),
                );
                if strict_columns && header.as_deref() != Some(schema.columns.as_slice()) {
                    return Err(header_mismatch_error(&schema.columns, header.as_deref()));
                }
            } else {
                if strict_columns && record.len() != schema.columns.len() {
                    return Err(format!(
                        "CSV data row {} has {} columns; the header requires {}.",
                        record_index + 1,
                        record.len(),
                        schema.columns.len()
                    ));
                }
                data_rows += 1;
            }
            continue;
        }

        let section = record
            .get(0)
            .unwrap_or("")
            .trim_start_matches('\u{feff}')
            .to_ascii_lowercase();
        if !schema
            .sections
            .iter()
            .any(|expected| section.contains(&expected.to_ascii_lowercase()))
        {
            continue;
        }
        section_found = true;
        match record.get(1) {
            Some("Header") if header.is_none() => {
                header = Some(record.iter().skip(2).map(ToOwned::to_owned).collect())
            }
            Some("Data") => data_rows += 1,
            _ => {}
        }
    }

    if !flat_report && !section_found {
        return Err(format!(
            "The CSV does not match the {query_type} schema: expected section is missing."
        ));
    }
    if strict_columns && header.as_deref() != Some(schema.columns.as_slice()) {
        return Err(header_mismatch_error(&schema.columns, header.as_deref()));
    }

    Ok(ValidationResult {
        schema_version: schema.version_number,
        data_rows,
        strict_columns,
    })
}

fn header_mismatch_error(expected: &[String], actual: Option<&[String]>) -> String {
    let actual = actual.unwrap_or_default();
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
        "CSV header does not match the schema: expected {} columns, found {}; column {} expected '{expected_column}' but found '{actual_column}'.",
        expected.len(),
        actual.len(),
        first_difference + 1
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_header_and_data_row_column_errors() {
        let schema_dir = Path::new("schemas/flex");
        let header_error =
            validate_csv_bytes(b"ClientAccountID,Wrong\n", schema_dir, "cash").unwrap_err();
        assert!(header_error.contains("CSV header does not match the schema"));
        assert!(header_error.contains("expected 45 columns, found 2"));
        assert!(header_error.contains("column 2 expected 'AccountAlias' but found 'Wrong'"));

        let schema = schema_for_report(
            schema_dir,
            "cash",
            Timestamp::now().to_zoned_datetime(TimeZone::UTC).date(),
        )
        .unwrap();
        let csv = format!("{}\nonly-one-value\n", schema.columns.join(","));
        assert_eq!(
            validate_csv_bytes(csv.as_bytes(), schema_dir, "cash").unwrap_err(),
            "CSV data row 2 has 1 columns; the header requires 45."
        );
    }
}
