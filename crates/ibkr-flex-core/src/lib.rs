//! Public, storage-agnostic building blocks shared by the IBKR Flex downloader
//! and the private Keronext client.

mod collection_csv;
mod scan;
mod workspace_csv;
mod workspace_rules;
mod yaml_configuration;

pub use collection_csv::{
    COLLECTION_CONFIGURATION_COLUMNS, CollectionConfiguration, FLEX_QUERY_TYPES,
    SynchronizationPreview, SynchronizationStrategy, export_collection_configurations,
    export_collection_configurations_with_flex_tokens, parse_collection_configurations,
    preview_synchronization, validate_unique_flex_queries, validate_unique_portfolio_names,
};
pub use scan::{
    ScanConfiguration, ScanFieldMapping, ScanResult, parse_scan_configuration, scan_csv,
};
pub use workspace_csv::{
    WORKSPACE_CONFIGURATION_COLUMNS, WorkspacePortfolioConfiguration,
    export_workspace_configurations, parse_workspace_configurations,
};
pub use workspace_rules::{
    WORKSPACE_RULE_COLUMNS, WorkspaceResolutionStrategy, WorkspaceRule, export_workspace_rules,
    parse_workspace_rules, resolve_workspaces,
};
pub use yaml_configuration::{
    CURRENT_YAML_SCHEMA_VERSION, LEGACY_YAML_SCHEMA_VERSION, YamlConfiguration, YamlPortfolio,
    YamlWorkspace, export_yaml_configuration, parse_yaml_configuration,
};

pub type Result<T> = std::result::Result<T, String>;

pub const DEFAULT_ARCHIVE_ROOT: &str = "downloads";
