use crate::{FLEX_QUERY_TYPES, Result};
use serde::{Deserialize, Serialize};
use serde_yaml::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Exchange projection shared with the private Keronext CLI. Unknown fields
/// remain opaque to this public crate and are round-tripped semantically.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct YamlConfiguration {
    pub schema_version: u8,
    pub workspaces: BTreeMap<String, YamlWorkspace>,
    #[serde(flatten)]
    pub extensions: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct YamlWorkspace {
    pub portfolios: Vec<YamlPortfolio>,
    #[serde(flatten)]
    pub extensions: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct YamlPortfolio {
    pub local_portfolio_id: String,
    pub alias: String,
    pub portfolio_type: String,
    pub flex_queries: BTreeMap<String, u64>,
    #[serde(flatten)]
    pub extensions: BTreeMap<String, Value>,
}

/// Parses the public YAML projection. Extensions such as `keronext` are not
/// interpreted and cannot trigger a network request from this crate.
pub fn parse_yaml_configuration(content: &str) -> Result<YamlConfiguration> {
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
    if configuration.schema_version != 1 {
        return Err("YAML schema_version must be 1.".to_owned());
    }
    if configuration.workspaces.is_empty() {
        return Err("YAML configuration must contain at least one workspace.".to_owned());
    }
    for (workspace_name, workspace) in &configuration.workspaces {
        validate_alias(workspace_name, "workspace")?;
        if workspace.portfolios.is_empty() {
            return Err(format!(
                "Workspace {workspace_name} must contain at least one portfolio."
            ));
        }
        let mut aliases = BTreeSet::new();
        let mut identifiers = BTreeSet::new();
        for portfolio in &workspace.portfolios {
            if !is_uuid(&portfolio.local_portfolio_id) {
                return Err(format!(
                    "Portfolio {} has an invalid local_portfolio_id.",
                    portfolio.alias
                ));
            }
            validate_alias(&portfolio.alias, "portfolio alias")?;
            if !aliases.insert(portfolio.alias.to_ascii_lowercase()) {
                return Err(format!(
                    "Workspace {workspace_name} contains duplicate portfolio alias {}.",
                    portfolio.alias
                ));
            }
            if !identifiers.insert(&portfolio.local_portfolio_id) {
                return Err(format!(
                    "Workspace {workspace_name} contains duplicate local_portfolio_id {}.",
                    portfolio.local_portfolio_id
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

fn is_uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            matches!(index, 8 | 13 | 18 | 23)
                .then_some(byte == b'-')
                .unwrap_or_else(|| byte.is_ascii_hexdigit())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENRICHED: &str = r#"
schema_version: 1
workspaces:
  personal:
    portfolios:
      - local_portfolio_id: 8ca6d13f-4b3e-4b84-a3bc-8a6c8ccdaa77
        alias: zulu
        portfolio_type: live
        flex_queries:
          trades: 1738669
        keronext:
          organization_id: remote-organization
          accounts:
            entries:
              - account_id: remote-account
                alias: main-eur
      - local_portfolio_id: 4a36d13f-4b3e-4b84-a3bc-8a6c8ccdaa77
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
    fn given_an_invalid_public_projection_when_parsed_then_extensions_do_not_make_it_valid() {
        let invalid = ENRICHED.replace("schema_version: 1", "schema_version: 2");
        assert_eq!(
            parse_yaml_configuration(&invalid).unwrap_err(),
            "YAML schema_version must be 1."
        );
    }
}
