use crate::{Result, validate::validate_csv_content};
use jiff::civil::Date;
use regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MonthlyKey {
    pub workspace: String,
    pub portfolio: String,
    pub query_type: String,
    pub month: String,
}

#[derive(Default)]
pub struct Inventory {
    pub available: BTreeSet<MonthlyKey>,
    pub issues: Vec<String>,
    files: BTreeMap<MonthlyKey, Vec<PathBuf>>,
}

impl Inventory {
    /// Returns the validated archived CSV files for one Flex Query type.
    pub fn files_for_query(&self, query_type: &str) -> Vec<PathBuf> {
        self.files
            .iter()
            .filter(|(key, _)| key.query_type == query_type)
            .flat_map(|(_, files)| files.iter().cloned())
            .collect()
    }

    pub fn duplicate_warnings(&self) -> Vec<String> {
        self.files
            .iter()
            .filter(|(_, files)| files.len() > 1)
            .map(|(key, files)| {
                format!(
                    "multiple valid files for {} / {} / {} / {}: {}",
                    key.workspace,
                    key.portfolio,
                    key.query_type,
                    key.month,
                    files
                        .iter()
                        .map(|file| file.display().to_string())
                        .collect::<Vec<_>>()
                        .join("; ")
                )
            })
            .collect()
    }
}

pub fn scan_query_directory(
    inventory: &mut Inventory,
    workspace: &str,
    portfolio: &str,
    query_type: &str,
    directory: &Path,
    schema_dir: &Path,
) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().and_then(|name| name.to_str()) == Some("sandbox") {
                continue;
            }
            scan_query_directory(
                inventory, workspace, portfolio, query_type, &path, schema_dir,
            );
        } else if path.extension().and_then(|value| value.to_str()) == Some("csv") {
            match monthly_periods(&path).and_then(|months| {
                validate_csv_content(&path, schema_dir, query_type).map(|_| months)
            }) {
                Ok(months) => {
                    for month in months {
                        let key = MonthlyKey {
                            workspace: workspace.to_owned(),
                            portfolio: portfolio.to_owned(),
                            query_type: query_type.to_owned(),
                            month,
                        };
                        inventory.available.insert(key.clone());
                        inventory.files.entry(key).or_default().push(path.clone());
                    }
                }
                Err(error) => inventory
                    .issues
                    .push(format!("{}: {error}", path.display())),
            }
        }
    }
}

fn monthly_periods(path: &Path) -> Result<Vec<String>> {
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .ok_or("filename is not valid UTF-8.")?;
    let regex = Regex::new(r"\d{8}").expect("constant date regex");
    let dates = regex
        .find_iter(stem)
        .filter(|item| {
            let bytes = stem.as_bytes();
            (item.start() == 0 || !bytes[item.start() - 1].is_ascii_digit())
                && (item.end() == bytes.len() || !bytes[item.end()].is_ascii_digit())
        })
        .collect::<Vec<_>>();
    if dates.len() != 2 {
        return Err("filename must contain exactly two YYYYMMDD dates.".to_owned());
    }
    if dates[0].end() == dates[1].start() {
        return Err(
            "filename dates must be separated by at least one non-digit character.".to_owned(),
        );
    }
    let parse = |value: &str| -> Result<Date> {
        format!("{}-{}-{}", &value[0..4], &value[4..6], &value[6..8])
            .parse()
            .map_err(|_| "filename contains an invalid YYYYMMDD date.".to_owned())
    };
    let start = parse(dates[0].as_str())?;
    let end = parse(dates[1].as_str())?;
    if end < start {
        return Err("filename end date precedes start date.".to_owned());
    }
    let mut month = start.first_of_month();
    let last_month = end.first_of_month();
    let mut months = Vec::new();
    while month <= last_month {
        months.push(format!("{:04}{:02}", month.year(), month.month()));
        if month == last_month {
            break;
        }
        month = month
            .last_of_month()
            .tomorrow()
            .expect("month has a successor")
            .first_of_month();
    }
    Ok(months)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn maps_report_date_ranges_to_their_covered_calendar_months() {
        assert_eq!(
            monthly_periods(Path::new("x.20250701-20250731.csv")).unwrap(),
            vec!["202507"]
        );
        assert_eq!(
            monthly_periods(Path::new("flex.100000001.Cash.20250101.20250331.csv")).unwrap(),
            vec!["202501", "202502", "202503"]
        );
        assert!(monthly_periods(Path::new("x.20250701.csv")).is_err());
        assert!(monthly_periods(Path::new("x.2025070120250731.csv")).is_err());
    }

    #[test]
    fn reports_each_file_when_a_month_has_duplicates() {
        let key = MonthlyKey {
            workspace: "workspace".to_owned(),
            portfolio: "portfolio".to_owned(),
            query_type: "cash".to_owned(),
            month: "202507".to_owned(),
        };
        let inventory = Inventory {
            available: BTreeSet::from([key.clone()]),
            issues: Vec::new(),
            files: BTreeMap::from([(
                key,
                vec![PathBuf::from("first.csv"), PathBuf::from("second.csv")],
            )]),
        };
        assert_eq!(
            inventory.duplicate_warnings(),
            vec![
                "multiple valid files for workspace / portfolio / cash / 202507: first.csv; second.csv"
                    .to_owned()
            ]
        );
    }
}
