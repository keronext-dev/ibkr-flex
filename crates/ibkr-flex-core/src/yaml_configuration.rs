use crate::{FLEX_QUERY_TYPES, Result};
use serde::{Deserialize, Serialize};
use serde_yaml::{Mapping, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const CURRENT_YAML_SCHEMA_VERSION: &str = "1.0.1";
pub const LEGACY_YAML_SCHEMA_VERSION: u8 = 1;

/// Exchange projection shared with the private Keronext CLI. Unknown fields
/// remain opaque to this public crate and are round-tripped semantically.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct YamlConfiguration {
    pub schema_version: String,
    pub workspaces: BTreeMap<String, YamlWorkspace>,
    #[serde(flatten)]
    pub extensions: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct YamlWorkspace {
    /// Logical, portable archive root; `$HOME` is expanded only locally.
    pub path: String,
    pub portfolios: Vec<YamlPortfolio>,
    #[serde(flatten)]
    pub extensions: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct YamlPortfolio {
    pub alias: String,
    pub portfolio_type: String,
    pub flex_queries: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flex_token: Option<String>,
    #[serde(flatten)]
    pub extensions: BTreeMap<String, Value>,
}

#[derive(Deserialize)]
struct SchemaVersion {
    schema_version: SchemaVersionValue,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SchemaVersionValue {
    LegacyInteger(u8),
    Semantic(String),
}

#[derive(Deserialize)]
struct LegacyYamlConfiguration {
    workspaces: BTreeMap<String, LegacyYamlWorkspace>,
}

#[derive(Deserialize)]
struct LegacyYamlWorkspace {
    #[serde(default)]
    path: Option<String>,
}

/// Parses the public YAML projection. Extensions such as `keronext` are not
/// interpreted and cannot trigger a network request from this crate.
pub fn parse_yaml_configuration(content: &str) -> Result<YamlConfiguration> {
    let version: SchemaVersion = serde_yaml::from_str(content)
        .map_err(|error| format!("Invalid YAML configuration: {error}"))?;
    match version.schema_version {
        SchemaVersionValue::LegacyInteger(LEGACY_YAML_SCHEMA_VERSION) => {
            return migrate_legacy_schema_version(content);
        }
        SchemaVersionValue::LegacyInteger(version) => {
            return Err(format!(
                "Unsupported YAML schema_version {version}. Supported version: {CURRENT_YAML_SCHEMA_VERSION}."
            ));
        }
        SchemaVersionValue::Semantic(version) if version == CURRENT_YAML_SCHEMA_VERSION => {}
        SchemaVersionValue::Semantic(version) => {
            return Err(format!(
                "Unsupported YAML schema_version {version}. Supported version: {CURRENT_YAML_SCHEMA_VERSION}."
            ));
        }
    }
    let configuration: YamlConfiguration = serde_yaml::from_str(content)
        .map_err(|error| format!("Invalid YAML configuration: {error}"))?;
    validate(&configuration)?;
    Ok(configuration)
}

/// Renders a deterministic public projection while retaining unknown YAML
/// values. Formatting, comments, anchors and mapping order are intentionally
/// outside the MVP semantic-preservation guarantee.
pub fn export_yaml_configuration(configuration: &YamlConfiguration) -> Result<String> {
    validate(configuration)?;
    let mut normalized = configuration.clone();
    for workspace in normalized.workspaces.values_mut() {
        workspace
            .portfolios
            .sort_by(|left, right| left.alias.cmp(&right.alias));
    }
    serde_yaml::to_string(&normalized)
        .map_err(|error| format!("Could not export YAML configuration: {error}"))
}

fn validate(configuration: &YamlConfiguration) -> Result<()> {
    if configuration.schema_version != CURRENT_YAML_SCHEMA_VERSION {
        return Err(format!(
            "YAML schema_version must be {CURRENT_YAML_SCHEMA_VERSION}."
        ));
    }
    if configuration.workspaces.is_empty() {
        return Err("YAML configuration must contain at least one workspace.".to_owned());
    }
    for (workspace_name, workspace) in &configuration.workspaces {
        validate_alias(workspace_name, "workspace")?;
        if workspace.path.trim().is_empty() {
            return Err(format!("Workspace {workspace_name} has no path."));
        }
        if workspace.portfolios.is_empty() {
            return Err(format!(
                "Workspace {workspace_name} must contain at least one portfolio."
            ));
        }
        let mut aliases = BTreeSet::new();
        for portfolio in &workspace.portfolios {
            validate_alias(&portfolio.alias, "portfolio alias")?;
            if !aliases.insert(portfolio.alias.to_ascii_lowercase()) {
                return Err(format!(
                    "Workspace {workspace_name} contains duplicate portfolio alias {}.",
                    portfolio.alias
                ));
            }
            if !matches!(portfolio.portfolio_type.as_str(), "live" | "paper") {
                return Err(format!(
                    "Portfolio {} has an invalid portfolio_type.",
                    portfolio.alias
                ));
            }
            if portfolio.flex_queries.is_empty() {
                return Err(format!("Portfolio {} has no Flex Query.", portfolio.alias));
            }
            if portfolio
                .flex_token
                .as_deref()
                .is_some_and(|token| token.trim().is_empty())
            {
                return Err(format!(
                    "Portfolio {} has an empty Flex token.",
                    portfolio.alias
                ));
            }
            for (query_type, query_id) in &portfolio.flex_queries {
                if !FLEX_QUERY_TYPES.contains(&query_type.as_str()) || *query_id == 0 {
                    return Err(format!(
                        "Portfolio {} has an invalid Flex Query {query_type}.",
                        portfolio.alias
                    ));
                }
            }
        }
    }
    Ok(())
}

fn migrate_legacy_schema_version(content: &str) -> Result<YamlConfiguration> {
    let legacy: LegacyYamlConfiguration = serde_yaml::from_str(content)
        .map_err(|error| format!("Invalid YAML configuration: {error}"))?;
    let missing_path = legacy
        .workspaces
        .iter()
        .find(|(_, workspace)| workspace.path.as_deref().is_none_or(str::is_empty))
        .map(|(name, _)| name);
    if let Some(workspace) = missing_path {
        return Err(format!(
            "YAML schema_version 1 is obsolete: workspace {workspace} has no path. Migrate the document to schema_version: {CURRENT_YAML_SCHEMA_VERSION}."
        ));
    }
    let mut document: Mapping = serde_yaml::from_str(content)
        .map_err(|error| format!("Invalid YAML configuration: {error}"))?;
    document.insert(
        Value::String("schema_version".to_owned()),
        Value::String(CURRENT_YAML_SCHEMA_VERSION.to_owned()),
    );
    let configuration: YamlConfiguration = serde_yaml::from_value(Value::Mapping(document))
        .map_err(|error| format!("Invalid YAML configuration: {error}"))?;
    validate(&configuration)?;
    Ok(configuration)
}

fn validate_alias(value: &str, label: &str) -> Result<()> {
    if value.is_empty()
        || value.len() > 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(format!("Invalid {label}."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENRICHED: &str = r#"
schema_version: 1.0.1
workspaces:
  personal:
    path: $HOME/ibkr/personal
    portfolios:
      - portfolio_id: 8ca6d13f-4b3e-4b84-a3bc-8a6c8ccdaa77
        alias: zulu
        portfolio_type: live
        flex_queries:
          trades: 1738669
        keronext:
          organization_id: remote-organization
          organization_alias: personal
          accounts:
            entries:
              - account_id: remote-account
                alias: main-eur
      - portfolio_id: 4a36d13f-4b3e-4b84-a3bc-8a6c8ccdaa77
        alias: alpha
        portfolio_type: paper
        flex_queries:
          cash: 1738666
    retained_workspace_value: true
retained_document_value:
  opaque: [one, two]
"#;

    #[test]
    fn given_an_enriched_yaml_when_parsed_then_public_projection_is_usable() {
        let configuration = parse_yaml_configuration(ENRICHED).expect("valid enriched YAML");
        assert_eq!(configuration.workspaces["personal"].portfolios.len(), 2);
        assert!(
            configuration.workspaces["personal"].portfolios[0]
                .extensions
                .contains_key("keronext")
        );
    }

    #[test]
    fn given_an_enriched_yaml_when_exported_then_extensions_are_preserved_semantically() {
        let configuration = parse_yaml_configuration(ENRICHED).expect("valid enriched YAML");
        let exported = export_yaml_configuration(&configuration).expect("export YAML");
        let reparsed = parse_yaml_configuration(&exported).expect("reparse exported YAML");
        assert_eq!(reparsed.extensions, configuration.extensions);
        assert_eq!(
            reparsed.workspaces["personal"].portfolios[1].extensions,
            configuration.workspaces["personal"].portfolios[0].extensions
        );
        assert!(exported.find("alias: alpha").unwrap() < exported.find("alias: zulu").unwrap());
    }

    #[test]
    fn given_an_unsupported_public_projection_when_parsed_then_it_is_rejected() {
        let invalid = ENRICHED.replace("schema_version: 1.0.1", "schema_version: 1.0.2");
        assert_eq!(
            parse_yaml_configuration(&invalid).unwrap_err(),
            "Unsupported YAML schema_version 1.0.2. Supported version: 1.0.1."
        );
    }

    #[test]
    fn given_a_v1_document_without_workspace_path_when_parsed_then_it_explains_the_required_migration()
     {
        let legacy = "schema_version: 1\nworkspaces:\n  personal:\n    portfolios: []\n";
        assert_eq!(
            parse_yaml_configuration(legacy).unwrap_err(),
            "YAML schema_version 1 is obsolete: workspace personal has no path. Migrate the document to schema_version: 1.0.1."
        );
    }

    #[test]
    fn given_a_v1_document_with_the_current_workspace_shape_when_parsed_then_it_is_normalized() {
        let legacy = "schema_version: 1\nworkspaces:\n  personal:\n    path: /tmp/personal\n    portfolios:\n      - alias: cto\n        portfolio_type: live\n        flex_queries:\n          cash: 42\n";
        let configuration = parse_yaml_configuration(legacy).unwrap();
        assert_eq!(configuration.schema_version, CURRENT_YAML_SCHEMA_VERSION);
    }
}
