use crate::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Schema deliberately kept small: paths are local-machine state and are never
/// part of a configuration CSV.
pub const WORKSPACE_CONFIGURATION_COLUMNS: [&str; 6] = [
    "workspace",
    "portfolio",
    "environment",
    "query_type",
    "query_id",
    "token",
];

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct WorkspacePortfolioConfiguration {
    pub workspace: String,
    pub portfolio: String,
    pub environment: String,
    pub flex_token: Option<String>,
    pub query_ids: BTreeMap<String, u64>,
}

impl WorkspacePortfolioConfiguration {
    pub fn key(&self) -> (&str, &str) {
        (&self.workspace, &self.portfolio)
    }
}

/// Parses the alpha workspace CSV.  This intentionally does not accept the
/// previous UUID/account schema: there is no implicit default workspace.
pub fn parse_workspace_configurations(
    content: &str,
) -> Result<Vec<WorkspacePortfolioConfiguration>> {
    let delimiter = if content.lines().next().unwrap_or_default().contains(';') {
        b';'
    } else {
        b','
    };
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .trim(csv::Trim::All)
        .from_reader(content.as_bytes());
    let header = reader
        .headers()
        .map_err(|error| format!("Invalid workspace configuration CSV: {error}"))?
        .clone();
    if header.iter().collect::<Vec<_>>() != WORKSPACE_CONFIGURATION_COLUMNS {
        return Err("Workspace configuration CSV columns must be workspace, portfolio, environment, query_type, query_id, token.".to_owned());
    }
    let mut configurations = BTreeMap::<(String, String), WorkspacePortfolioConfiguration>::new();
    for (row_index, record) in reader.records().enumerate() {
        let row = row_index + 2;
        let record = record.map_err(|error| format!("Invalid row {row}: {error}"))?;
        let value = |column: usize| record.get(column).unwrap_or("").trim();
        let workspace = value(0);
        let portfolio = value(1);
        let environment = value(2);
        let query_type = value(3);
        let query_id = value(4)
            .parse::<u64>()
            .map_err(|_| format!("Row {row}: query_id must be a positive Flex Query ID."))?;
        let token = (!value(5).is_empty()).then(|| value(5).to_owned());
        validate_identifier(workspace, "workspace", row)?;
        validate_identifier(portfolio, "portfolio", row)?;
        if !matches!(environment, "live" | "paper") {
            return Err(format!("Row {row}: environment must be live or paper."));
        }
        if !super::FLEX_QUERY_TYPES.contains(&query_type) {
            return Err(format!("Row {row}: unknown Flex Query: {query_type}."));
        }
        if query_id == 0 {
            return Err(format!(
                "Row {row}: query_id must be a positive Flex Query ID."
            ));
        }
        let key = (workspace.to_owned(), portfolio.to_owned());
        let entry = configurations
            .entry(key)
            .or_insert_with(|| WorkspacePortfolioConfiguration {
                workspace: workspace.to_owned(),
                portfolio: portfolio.to_owned(),
                environment: environment.to_owned(),
                flex_token: token.clone(),
                query_ids: BTreeMap::new(),
            });
        if entry.environment != environment || entry.flex_token != token {
            return Err(format!(
                "Row {row}: metadata differs for workspace and portfolio."
            ));
        }
        if entry
            .query_ids
            .insert(query_type.to_owned(), query_id)
            .is_some()
        {
            return Err(format!(
                "Row {row}: duplicate Flex Query for workspace and portfolio."
            ));
        }
    }
    if configurations.is_empty() {
        return Err("Workspace configuration CSV has no row.".to_owned());
    }
    Ok(configurations.into_values().collect())
}

pub fn export_workspace_configurations(
    configurations: &[WorkspacePortfolioConfiguration],
    include_tokens: bool,
) -> Result<String> {
    let mut writer = csv::WriterBuilder::new()
        .delimiter(b';')
        .from_writer(Vec::new());
    writer
        .write_record(WORKSPACE_CONFIGURATION_COLUMNS)
        .map_err(|error| error.to_string())?;
    for configuration in configurations {
        for (query_type, query_id) in &configuration.query_ids {
            let record = [
                configuration.workspace.as_str(),
                configuration.portfolio.as_str(),
                configuration.environment.as_str(),
                query_type.as_str(),
                &query_id.to_string(),
                if include_tokens {
                    configuration.flex_token.as_deref().unwrap_or_default()
                } else {
                    ""
                },
            ];
            writer
                .write_record(record)
                .map_err(|error| error.to_string())?;
        }
    }
    String::from_utf8(writer.into_inner().map_err(|error| error.to_string())?)
        .map_err(|error| error.to_string())
}

fn validate_identifier(value: &str, name: &str, row: usize) -> Result<()> {
    let reserved = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if value.is_empty()
        || value.len() > 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        || reserved.contains(&value.to_ascii_uppercase().as_str())
    {
        return Err(format!("Row {row}: invalid {name} identifier."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "workspace;portfolio;environment;query_type;query_id;token";

    #[test]
    fn aggregates_queries_by_workspace_and_portfolio() {
        let value =
            format!("{HEADER}\nprod;cto;live;cash;42;secret\nprod;cto;live;trades;43;secret\n");
        let configurations = parse_workspace_configurations(&value).unwrap();
        assert_eq!(configurations.len(), 1);
        assert_eq!(configurations[0].query_ids["trades"], 43);
    }

    #[test]
    fn keeps_same_portfolio_separate_in_two_workspaces() {
        let value = format!("{HEADER}\ntest;cto;paper;cash;42;one\nprod;cto;live;cash;43;two\n");
        assert_eq!(parse_workspace_configurations(&value).unwrap().len(), 2);
    }

    #[test]
    fn rejects_old_csv_and_unsafe_identifiers() {
        assert!(parse_workspace_configurations("account;account_type\na;live\n").is_err());
        assert!(
            parse_workspace_configurations(&format!("{HEADER}\nprod/../../x;cto;live;cash;1;\n"))
                .is_err()
        );
    }
}
