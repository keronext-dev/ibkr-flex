use crate::Result;
use regex::Regex;
use serde::{Deserialize, Serialize};

pub const WORKSPACE_RULE_COLUMNS: [&str; 4] = ["workspace", "path", "uuid", "regex"];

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
    pub uuid: Option<String>,
    pub regex: Option<String>,
}

/// Parses rules without changing their source order. Every expression is
/// compiled before a caller can persist the returned vector.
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
        return Err("Workspace CSV columns must be workspace, path, uuid, regex.".to_owned());
    }
    let mut rules = Vec::new();
    for (index, row) in reader.records().enumerate() {
        let line = index + 2;
        let row = row.map_err(|error| format!("Invalid row {line}: {error}"))?;
        let value = |i| row.get(i).unwrap_or("").trim();
        let rule = WorkspaceRule {
            workspace: value(0).to_owned(),
            path: value(1).to_owned(),
            uuid: (!value(2).is_empty()).then(|| value(2).to_owned()),
            regex: (!value(3).is_empty()).then(|| value(3).to_owned()),
        };
        if rule.workspace.is_empty()
            || rule.path.is_empty()
            || (rule.uuid.is_none() && rule.regex.is_none())
        {
            return Err(format!(
                "Row {line}: workspace and path are required, with at least UUID or regex."
            ));
        }
        if rule.uuid.as_deref().is_some_and(|uuid| !is_uuid(uuid)) {
            return Err(format!("Row {line}: invalid UUID."));
        }
        if let Some(regex) = &rule.regex {
            Regex::new(regex).map_err(|error| format!("Row {line}: invalid regex: {error}"))?;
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
    uuid: &str,
    portfolio: &str,
    strategy: WorkspaceResolutionStrategy,
) -> Result<Vec<&'a WorkspaceRule>> {
    let mut selected = Vec::new();
    for rule in rules {
        let uuid_matches = rule.uuid.as_deref().is_none_or(|expected| expected == uuid);
        let regex_matches = match &rule.regex {
            Some(expression) => Regex::new(expression)
                .map_err(|_| "Invalid regex in stored workspace rule.".to_owned())?
                .is_match(portfolio),
            None => true,
        };
        if uuid_matches
            && regex_matches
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
            .write_record([
                &rule.workspace,
                &rule.path,
                rule.uuid.as_deref().unwrap_or_default(),
                rule.regex.as_deref().unwrap_or_default(),
            ])
            .map_err(|error| error.to_string())?;
    }
    String::from_utf8(writer.into_inner().map_err(|error| error.to_string())?)
        .map_err(|error| error.to_string())
}

fn is_uuid(value: &str) -> bool {
    value.len() == 36
        && [8, 13, 18, 23]
            .iter()
            .all(|i| value.as_bytes().get(*i) == Some(&b'-'))
        && value
            .bytes()
            .enumerate()
            .all(|(i, b)| [8, 13, 18, 23].contains(&i) || b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "550e8400-e29b-41d4-a716-446655440000";
    #[test]
    fn preserves_order_and_resolves_first_or_all() {
        let rules = parse_workspace_rules(&format!(
            "workspace;path;uuid;regex\nfirst;$HOME/a;{ID};^cto$\nsecond;/tmp/b;{ID};^cto$\n"
        ))
        .unwrap();
        assert_eq!(
            resolve_workspaces(&rules, ID, "cto", WorkspaceResolutionStrategy::FirstMatch)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            resolve_workspaces(&rules, ID, "cto", WorkspaceResolutionStrategy::AllMatch)
                .unwrap()
                .iter()
                .map(|rule| rule.workspace.as_str())
                .collect::<Vec<_>>(),
            ["first", "second"]
        );
    }
    #[test]
    fn rejects_invalid_expression() {
        assert!(
            parse_workspace_rules(&format!("workspace;path;uuid;regex\na;/tmp;{ID};[\n")).is_err()
        );
    }

    #[test]
    fn accepts_uuid_or_regex_and_combines_them_when_both_are_present() {
        let rules = parse_workspace_rules(&format!(
            "workspace;path;uuid;regex\nby-id;/tmp;{ID};\nby-name;/tmp;;^cto$\nboth;/tmp;{ID};^cto$\n"
        )).unwrap();
        assert_eq!(
            resolve_workspaces(&rules, ID, "cto", WorkspaceResolutionStrategy::AllMatch)
                .unwrap()
                .len(),
            3
        );
        assert_eq!(
            resolve_workspaces(&rules, ID, "other", WorkspaceResolutionStrategy::AllMatch)
                .unwrap()
                .len(),
            1
        );
        assert!(parse_workspace_rules("workspace;path;uuid;regex\na;/tmp;;\n").is_err());
    }
}
