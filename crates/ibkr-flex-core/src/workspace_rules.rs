use crate::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const WORKSPACE_RULE_COLUMNS: [&str; 3] = ["workspace", "path", "portfolio_file"];

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum WorkspaceResolutionStrategy {
    #[default]
    FirstMatch,
    AllMatch,
}

impl WorkspaceResolutionStrategy {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "FIRST_MATCH" => Ok(Self::FirstMatch),
            "ALL_MATCH" => Ok(Self::AllMatch),
            _ => Err("Workspace resolution strategy must be FIRST_MATCH or ALL_MATCH.".to_owned()),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct WorkspaceRule {
    pub workspace: String,
    /// Logical, portable path; `$HOME` is expanded only by the local adapter.
    pub path: String,
    /// Stable input CSV filename identifying the configured portfolio.
    pub portfolio_file: String,
}

/// Parses rules without changing their source order.
pub fn parse_workspace_rules(content: &str) -> Result<Vec<WorkspaceRule>> {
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
        .map_err(|error| format!("Invalid workspace CSV: {error}"))?
        .clone();
    if header.iter().collect::<Vec<_>>() != WORKSPACE_RULE_COLUMNS {
        return Err("Workspace CSV columns must be workspace, path, portfolio_file.".to_owned());
    }
    let mut rules = Vec::new();
    for (index, row) in reader.records().enumerate() {
        let line = index + 2;
        let row = row.map_err(|error| format!("Invalid row {line}: {error}"))?;
        let value = |i| row.get(i).unwrap_or("").trim();
        let rule = WorkspaceRule {
            workspace: value(0).to_owned(),
            path: value(1).to_owned(),
            portfolio_file: value(2).to_owned(),
        };
        if rule.workspace.is_empty() || rule.path.is_empty() || rule.portfolio_file.is_empty() {
            return Err(format!(
                "Row {line}: workspace, path and portfolio_file are required."
            ));
        }
        if Path::new(&rule.portfolio_file)
            .file_name()
            .and_then(|value| value.to_str())
            != Some(rule.portfolio_file.as_str())
            || !rule.portfolio_file.ends_with(".csv")
        {
            return Err(format!(
                "Row {line}: portfolio_file must be a CSV filename without a path."
            ));
        }
        rules.push(rule);
    }
    if rules.is_empty() {
        return Err("Workspace CSV has no row.".to_owned());
    }
    Ok(rules)
}

pub fn resolve_workspaces<'a>(
    rules: &'a [WorkspaceRule],
    portfolio_file: &str,
    strategy: WorkspaceResolutionStrategy,
) -> Result<Vec<&'a WorkspaceRule>> {
    let mut selected = Vec::new();
    for rule in rules {
        if rule.portfolio_file == portfolio_file
            && !selected
                .iter()
                .any(|item: &&WorkspaceRule| item.workspace == rule.workspace)
        {
            selected.push(rule);
            if strategy == WorkspaceResolutionStrategy::FirstMatch {
                break;
            }
        }
    }
    Ok(selected)
}

pub fn export_workspace_rules(rules: &[WorkspaceRule]) -> Result<String> {
    let mut writer = csv::WriterBuilder::new()
        .delimiter(b';')
        .from_writer(Vec::new());
    writer
        .write_record(WORKSPACE_RULE_COLUMNS)
        .map_err(|error| error.to_string())?;
    for rule in rules {
        writer
            .write_record([&rule.workspace, &rule.path, &rule.portfolio_file])
            .map_err(|error| error.to_string())?;
    }
    String::from_utf8(writer.into_inner().map_err(|error| error.to_string())?)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_order_and_resolves_first_or_all() {
        let rules = parse_workspace_rules(
            "workspace;path;portfolio_file\nfirst;$HOME/a;perso.csv\nsecond;/tmp/b;perso.csv\n",
        )
        .unwrap();
        assert_eq!(
            resolve_workspaces(&rules, "perso.csv", WorkspaceResolutionStrategy::FirstMatch)
                .unwrap()
                .iter()
                .map(|rule| rule.workspace.as_str())
                .collect::<Vec<_>>(),
            ["first"]
        );
        assert_eq!(
            resolve_workspaces(&rules, "perso.csv", WorkspaceResolutionStrategy::AllMatch)
                .unwrap()
                .iter()
                .map(|rule| rule.workspace.as_str())
                .collect::<Vec<_>>(),
            ["first", "second"]
        );
    }

    #[test]
    fn rejects_missing_or_non_filename_portfolio_file() {
        assert!(parse_workspace_rules("workspace;path;portfolio_file\na;/tmp;\n").is_err());
        assert!(parse_workspace_rules("workspace;path;portfolio_file\na;/tmp;a/b.csv\n").is_err());
    }
}
