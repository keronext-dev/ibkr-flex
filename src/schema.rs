use crate::Result;
use jiff::civil::Date;
use regex::Regex;
use serde::Deserialize;
use std::{fs, path::Path};

#[derive(Deserialize)]
pub struct Schema {
    date_start: String,
    date_end: Option<String>,
    pub version_number: String,
    pub(crate) sections: Vec<String>,
    pub(crate) columns: Vec<String>,
}

pub fn schema_for_report(
    schema_dir: &Path,
    query_type: &str,
    processing_date: Date,
) -> Result<Schema> {
    let type_dir = schema_dir.join(query_type);
    let entries = fs::read_dir(&type_dir)
        .map_err(|error| format!("Unable to read {}: {error}", type_dir.display()))?;
    let mut schema_paths = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|extension| extension.to_str()) == Some("json"))
        .collect::<Vec<_>>();
    schema_paths.sort();

    let mut matches = Vec::new();
    for path in schema_paths {
        let schema: Schema = read_json(&path)?;
        if schema_covers_processing_date(&schema, processing_date)? {
            matches.push((path, schema));
        }
    }

    match matches.len() {
        1 => Ok(matches.pop().expect("one schema").1),
        0 => Err(format!(
            "No schema applies to processing date {} in {}.",
            processing_date,
            type_dir.display()
        )),
        _ => Err(format!(
            "Multiple schemas apply to processing date {} in {}: validity periods overlap.",
            processing_date,
            type_dir.display()
        )),
    }
}

pub fn report_end_from_filename(file: &Path) -> Result<Date> {
    if file.extension().and_then(|extension| extension.to_str()) != Some("csv") {
        return Err(
            "The CSV file must be named YYYY, YYYY-MM, YYYY-MM-DD, or <start>_to_<end>.csv."
                .to_owned(),
        );
    }
    let period = file
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or("The CSV file must contain a valid period.")?;
    if let Some(end) = end_date_from_embedded_dates(period)? {
        return Ok(end);
    }
    if let Some((date_start, date_end)) = period.split_once("_to_") {
        let date_start = parse_day(date_start)?;
        let date_end = parse_day(date_end)?;
        if date_end < date_start {
            return Err("The CSV file end date must be on or after its start date.".to_owned());
        }
        return Ok(date_end);
    }
    match period.len() {
        4 => {
            let year = period
                .parse::<i32>()
                .map_err(|_| "The CSV file must contain a valid period.".to_owned())?;
            format!("{year}-01-01")
                .parse::<Date>()
                .map(|date| date.last_of_year())
                .map_err(|_| "The CSV file must contain a valid period.".to_owned())
        }
        7 => {
            let month = format!("{period}-01")
                .parse::<Date>()
                .map_err(|_| "The CSV file must contain a valid period.".to_owned())?;
            Ok(last_day(month))
        }
        10 => parse_day(period),
        _ => Err("The CSV file must contain a valid period.".to_owned()),
    }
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

pub(crate) fn read_json<T: for<'a> Deserialize<'a>>(path: impl AsRef<Path>) -> Result<T> {
    serde_json::from_slice(&fs::read(path).map_err(|error| error.to_string())?)
        .map_err(|error| error.to_string())
}

fn schema_covers_processing_date(schema: &Schema, processing_date: Date) -> Result<bool> {
    if schema.version_number.trim().is_empty() {
        return Err("version_number must not be empty.".to_owned());
    }
    let date_start = schema
        .date_start
        .parse::<Date>()
        .map_err(|_| "date_start must use YYYY-MM-DD format.".to_owned())?;
    let date_end = if let Some(date_end) = &schema.date_end {
        let date_end = date_end
            .parse::<Date>()
            .map_err(|_| "date_end must use YYYY-MM-DD format.".to_owned())?;
        if date_end < date_start {
            return Err("date_end must be on or after date_start.".to_owned());
        }
        Some(date_end)
    } else {
        None
    };
    Ok(processing_date >= date_start && date_end.is_none_or(|date| processing_date <= date))
}

fn parse_day(value: &str) -> Result<Date> {
    value
        .parse::<Date>()
        .map_err(|_| "The CSV file must contain a valid period.".to_owned())
}

fn last_day(month: Date) -> Date {
    month.last_of_month()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gets_the_end_date_from_supported_filenames() {
        assert_eq!(
            report_end_from_filename(Path::new("2026.csv")).unwrap(),
            "2026-12-31".parse::<Date>().unwrap()
        );
        assert_eq!(
            report_end_from_filename(Path::new("2026-08.csv")).unwrap(),
            "2026-08-31".parse::<Date>().unwrap()
        );
        assert_eq!(
            report_end_from_filename(Path::new("2025-08-03.csv")).unwrap(),
            "2025-08-03".parse::<Date>().unwrap()
        );
        assert_eq!(
            report_end_from_filename(Path::new("2025-08-03_to_2025-08-10.csv")).unwrap(),
            "2025-08-10".parse::<Date>().unwrap()
        );
        assert_eq!(
            report_end_from_filename(Path::new("flex.100000001.Cash.20250801.20250831.csv"))
                .unwrap(),
            "2025-08-31".parse::<Date>().unwrap()
        );
    }

    #[test]
    fn finds_the_last_day_of_leap_and_common_february() {
        assert_eq!(
            report_end_from_filename(Path::new("2024-02.csv")).unwrap(),
            "2024-02-29".parse::<Date>().unwrap()
        );
        assert_eq!(
            report_end_from_filename(Path::new("2025-02.csv")).unwrap(),
            "2025-02-28".parse::<Date>().unwrap()
        );
    }
}
