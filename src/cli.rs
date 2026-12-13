use crate::{
    Result, collection_store,
    fetch::download_report,
    inventory::{Inventory, scan_query_directory},
    validate::{SchemaMode, validate_csv_bytes, validate_csv_with_mode},
    workspace_store, yaml_store,
};
use ibkr_flex_core::{
    SynchronizationStrategy, export_collection_configurations,
    export_collection_configurations_with_flex_tokens, parse_collection_configurations,
    parse_workspace_rules, preview_synchronization, validate_unique_flex_queries,
};
use jiff::{Timestamp, civil::Date, tz::TimeZone};
use keronext_credentials_core::CredentialStore;
use keronext_vault_core::EncryptedVault;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const IBKR_MAX_DAYS: i64 = 365;
const FETCH_OPTIONS: &[&str] = &[
    "--uuid",
    "--workspace",
    "--portfolio",
    "--resolution",
    "--root",
    "--date",
    "--from",
    "--to",
    "--max-days",
    "--vault-file",
    "--passphrase-env",
];
const LIST_OPTIONS: &[&str] = &["--vault-file", "--passphrase-env"];
const VALIDATE_OPTIONS: &[&str] = &["--type", "--schema-dir", "--schema-mode"];
const INVENTORY_OPTIONS: &[&str] = &["--vault-file", "--passphrase-env", "--schema-dir"];
const INTERACTIVE_OPTIONS: &[&str] = &["--vault-file"];
const CONFIG_IMPORT_OPTIONS: &[&str] = &[
    "--vault-file",
    "--passphrase-env",
    "--strategy",
    "--confirm",
];
const CONFIG_EXPORT_OPTIONS: &[&str] = &["--vault-file", "--passphrase-env"];
const CONFIG_COMPLETE_TOKENS_OPTIONS: &[&str] = &["--vault-file", "--passphrase-env"];
const CONFIG_WORKSPACE_OPTIONS: &[&str] = &["--vault-file", "--passphrase-env"];
const CONFIG_SYNC_DIRECTORY_OPTIONS: &[&str] = &["--vault-file", "--passphrase-env", "--confirm"];
const CONFIG_YAML_OPTIONS: &[&str] = &["--vault-file", "--passphrase-env"];
const CONFIG_YAML_EXPORT_OPTIONS: &[&str] =
    &["--vault-file", "--passphrase-env", "--include-flex-tokens"];
const DEFAULT_VAULT_FILE: &str = "ibkr-flex.secrets";
const INTERACTIVE_MENU_ITEMS: &[&str] = &[
    "Download missing monthly reports (up to 12 months)",
    "Import YAML configuration into Store",
    "Export YAML configuration from Store",
    "Complete missing Flex tokens",
    "Replace an existing Flex token",
    "View portfolios, Flex Queries and workspaces",
    "Validate a CSV against a Flex Query schema",
    "Exit",
];

const USAGE: &str =
    "Usage: ibkr-flex-cli [interactive | fetch | validate | inventory | list | config]";

#[derive(Clone, Debug, Eq, PartialEq)]
struct DateRange {
    start: Date,
    end: Date,
    filename: String,
}

#[derive(Default, Debug, Eq, PartialEq)]
struct DownloadSummary {
    downloaded: usize,
    already_present: usize,
    failed: Vec<String>,
}

impl DownloadSummary {
    fn print(&self) {
        println!(
            "Summary: {} downloaded, {} already present, {} failed.",
            self.downloaded,
            self.already_present,
            self.failed.len()
        );
        for failure in &self.failed {
            eprintln!("- {failure}");
        }
    }

    fn record(&mut self, query_type: &str, result: Result<bool>) {
        match result {
            Ok(true) => self.downloaded += 1,
            Ok(false) => self.already_present += 1,
            Err(error) => self.failed.push(format!("{query_type}: {error}")),
        }
    }
}

pub async fn run(args: Vec<String>) -> Result<()> {
    match args.first().map(String::as_str) {
        Some("--help") | Some("-h") => {
            println!("{USAGE}");
            Ok(())
        }
        Some("--version") | Some("-V") => {
            println!("ibkr-flex-cli {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("fetch") => fetch(&args[1..]).await,
        Some("validate") => validate(&args[1..]),
        Some("inventory") => inventory(&args[1..]),
        Some("list") => list(&args[1..]),
        Some("config") => configuration(&args[1..]),
        Some("interactive") | None => interactive(&args[usize::from(!args.is_empty())..]).await,
        _ => Err(format!(
            "{USAGE}\nUse `ibkr-flex-cli --help` for the command list."
        )),
    }
}

fn configuration(args: &[String]) -> Result<()> {
    match args {
        [command, action, file, options @ ..]
            if command == "yaml" && action == "import" => config_yaml_import(file, options),
        [command, action, file, options @ ..]
            if command == "yaml" && action == "export" => config_yaml_export(file, options),
        [command, options @ ..] if command == "complete-tokens" => config_complete_tokens(options),
        _ => Err("Usage: ibkr-flex-cli config yaml import CONFIG.yaml --vault-file FILE --passphrase-env VARIABLE | config yaml export CONFIG.yaml [--include-flex-tokens] --vault-file FILE --passphrase-env VARIABLE | config complete-tokens --vault-file FILE --passphrase-env VARIABLE".to_owned()),
    }
}

fn config_workspace_add(name: &str, path: &str, options: &[String]) -> Result<()> {
    if !positional_args(options, CONFIG_WORKSPACE_OPTIONS)?.is_empty() {
        return Err("Unexpected argument for config workspace add.".to_owned());
    }
    let root = canonical_workspace_root(Path::new(path))?;
    let vault = config_vault(options)?;
    let passphrase = vault_passphrase(options)?;
    let mut workspaces = workspace_store::load_workspaces(&vault, &passphrase)?;
    if workspaces
        .iter()
        .any(|workspace| workspace.name.eq_ignore_ascii_case(name) && workspace.name != name)
    {
        return Err("Workspace names must not differ only by case.".to_owned());
    }
    for workspace in &workspaces {
        let other = canonical_workspace_root(&workspace.root)?;
        if root == other || root.starts_with(&other) || other.starts_with(&root) {
            return Err("Workspace roots must be distinct and must not be nested.".to_owned());
        }
    }
    workspaces.push(workspace_store::Workspace {
        name: name.to_owned(),
        root,
    });
    workspace_store::import_new(&vault, &passphrase, &workspaces, &[])?;
    println!("Workspace added.");
    Ok(())
}

fn config_workspace_import(file: &str, options: &[String]) -> Result<()> {
    if !positional_args(options, CONFIG_WORKSPACE_OPTIONS)?.is_empty() {
        return Err("Unexpected argument for config workspace import.".to_owned());
    }
    let vault = config_vault(options)?;
    let passphrase = vault_passphrase(options)?;
    let rules =
        parse_workspace_rules(&fs::read_to_string(file).map_err(|error| error.to_string())?)?;
    let configurations = collection_store::load_metadata(&vault, &passphrase)?;
    for rule in &rules {
        if !configurations
            .iter()
            .any(|configuration| configuration.source_filename == rule.portfolio_file)
        {
            return Err(format!(
                "Unknown portfolio_file in workspace CSV: {}.",
                rule.portfolio_file
            ));
        }
    }
    validate_workspace_rule_paths(&rules)?;
    let (strategy, _) = workspace_store::load_rules(&vault, &passphrase)?;
    workspace_store::replace_rules(&vault, &passphrase, strategy, &rules)?;
    println!("Workspace rules imported atomically.");
    Ok(())
}

fn config_workspace_strategy(value: &str, options: &[String]) -> Result<()> {
    if !positional_args(options, CONFIG_WORKSPACE_OPTIONS)?.is_empty() {
        return Err("Unexpected argument for config workspace strategy.".to_owned());
    }
    let strategy = ibkr_flex_core::WorkspaceResolutionStrategy::parse(value)?;
    let vault = config_vault(options)?;
    let passphrase = vault_passphrase(options)?;
    let (_, rules) = workspace_store::load_rules(&vault, &passphrase)?;
    workspace_store::replace_rules(&vault, &passphrase, strategy, &rules)?;
    println!("Workspace resolution strategy updated.");
    Ok(())
}

fn validate_workspace_rule_paths(rules: &[ibkr_flex_core::WorkspaceRule]) -> Result<()> {
    let mut roots = Vec::new();
    for rule in rules {
        let root = workspace_store::resolve_path(&rule.path)?;
        if roots.iter().any(|other: &PathBuf| {
            root == *other || root.starts_with(other) || other.starts_with(&root)
        }) {
            return Err("Workspace paths must be distinct and must not be nested.".to_owned());
        }
        roots.push(root);
    }
    Ok(())
}

fn canonical_workspace_root(path: &Path) -> Result<PathBuf> {
    if !path.is_dir() {
        return Err(format!(
            "Workspace path does not exist or is not a directory: {}.",
            path.display()
        ));
    }
    fs::canonicalize(path).map_err(|error| error.to_string())
}

fn config_sync_directory(directory: &str, options: &[String]) -> Result<()> {
    if !positional_args(options, CONFIG_SYNC_DIRECTORY_OPTIONS)?.is_empty() {
        return Err("Unexpected argument for config sync-directory.".to_owned());
    }
    let vault = config_vault(options)?;
    let passphrase = vault_passphrase(options)?;
    sync_directory(&vault, &passphrase, directory, option(options, "--confirm"))
}

/// Makes the store mirror the configuration CSV files currently present in a
/// directory. It is deliberately separate from additive import because files
/// removed from input cause corresponding store configurations to be removed.
fn sync_directory(
    vault: &EncryptedVault,
    passphrase: &str,
    directory: &str,
    confirmation: Option<&str>,
) -> Result<()> {
    let existing = collection_store::load(vault, passphrase)?;
    let mut entries = fs::read_dir(directory)
        .map_err(|error| error.to_string())?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    entries.sort_by_key(|entry| entry.file_name());
    let mut imported = Vec::new();
    for entry in entries {
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("csv") {
            continue;
        }
        if path.file_name().and_then(|name| name.to_str()) == Some("workspace.csv") {
            continue;
        }
        let filename = path
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or("Invalid configuration filename.")?
            .to_owned();
        let mut configuration = parse_source_configuration(&path, filename.clone())?;
        if let Some(current) = existing
            .iter()
            .find(|current| current.source_filename == filename)
        {
            configuration.uuid = current.uuid.clone();
        }
        imported.push(configuration);
    }
    if imported.is_empty() {
        return Err("No configuration CSV found; refusing to empty the store.".to_owned());
    }
    validate_unique_flex_queries(&imported)?;
    let workspace_file = [
        Path::new(directory).join("workspace.csv"),
        Path::new(directory)
            .parent()
            .map(|parent| parent.join("workspace.csv"))
            .unwrap_or_else(|| PathBuf::from("workspace.csv")),
    ]
    .into_iter()
    .find(|path| path.is_file());
    let workspace_rules = if let Some(path) = workspace_file {
        let rules =
            parse_workspace_rules(&fs::read_to_string(&path).map_err(|error| error.to_string())?)?;
        for rule in &rules {
            if !imported
                .iter()
                .any(|configuration| configuration.source_filename == rule.portfolio_file)
            {
                return Err(format!(
                    "Unknown portfolio_file in {}: {}.",
                    path.display(),
                    rule.portfolio_file
                ));
            }
        }
        validate_workspace_rule_paths(&rules)?;
        Some((path, rules))
    } else {
        None
    };
    let (workspace_strategy, stored_workspace_rules) =
        workspace_store::load_rules(vault, passphrase)?;
    let workspace_changed = workspace_rules
        .as_ref()
        .is_some_and(|(_, rules)| *rules != stored_workspace_rules);
    let additions = imported
        .iter()
        .filter(|configuration| {
            !existing
                .iter()
                .any(|current| current.uuid == configuration.uuid)
        })
        .map(|configuration| configuration.source_filename.as_str())
        .collect::<Vec<_>>();
    let updates = imported
        .iter()
        .filter(|configuration| {
            existing
                .iter()
                .find(|current| current.uuid == configuration.uuid)
                .is_some_and(|current| {
                    current.account != configuration.account
                        || current.account_type != configuration.account_type
                        || current.query_ids != configuration.query_ids
                })
        })
        .map(|configuration| configuration.source_filename.as_str())
        .collect::<Vec<_>>();
    let removals = existing
        .iter()
        .filter(|current| {
            !imported
                .iter()
                .any(|configuration| configuration.uuid == current.uuid)
        })
        .map(|configuration| configuration.source_filename.as_str())
        .collect::<Vec<_>>();
    println!("Synchronization preview for {directory}:");
    println!("Portfolio / Flex Query configurations:");
    print_sync_files("Add", &additions);
    print_sync_files("Update", &updates);
    print_sync_files("Remove", &removals);
    if let Some((path, rules)) = &workspace_rules {
        println!(
            "Workspace rules: {} ({} rule(s) from {})",
            if workspace_changed {
                "update"
            } else {
                "unchanged"
            },
            rules.len(),
            path.display()
        );
    }
    if additions.is_empty() && updates.is_empty() && removals.is_empty() && !workspace_changed {
        println!("Store is already synchronized; no changes were applied.");
        return Ok(());
    }
    let prompt = if additions.is_empty() && updates.is_empty() && removals.is_empty() {
        "Apply the workspace-rule update?".to_owned()
    } else if workspace_changed {
        format!(
            "Apply synchronization of {directory}: add {}, update {}, remove {} configuration(s), and update workspace rules?",
            additions.len(),
            updates.len(),
            removals.len()
        )
    } else {
        format!(
            "Apply synchronization of {directory}: add {}, update {}, remove {} configuration(s)?",
            additions.len(),
            updates.len(),
            removals.len()
        )
    };
    let confirmed = match confirmation {
        Some("APPLY") => true,
        Some(_) => return Err("--confirm must be APPLY.".to_owned()),
        None => confirm(&prompt, false)?,
    };
    if !confirmed {
        return Err("Synchronization cancelled; no changes were applied.".to_owned());
    }
    let mut snapshot = vault
        .snapshot(passphrase)
        .map_err(|_| "The store could not be unlocked.".to_owned())?;
    collection_store::apply_to_snapshot(
        &mut snapshot,
        &imported,
        SynchronizationStrategy::Replace,
    )?;
    if let Some((_, rules)) = workspace_rules {
        workspace_store::replace_rules_in_snapshot(&mut snapshot, workspace_strategy, &rules)?;
    }
    vault
        .replace_snapshot(snapshot, passphrase)
        .map_err(|_| "The store could not be replaced atomically.".to_owned())?;
    println!("Store synchronized atomically from {directory}.");
    Ok(())
}

fn print_sync_files(label: &str, files: &[&str]) {
    if files.is_empty() {
        println!("{label}: none");
    } else {
        println!("{label}: {}", files.join(", "));
    }
}

fn parse_source_configuration(
    path: &Path,
    source_filename: String,
) -> Result<ibkr_flex_core::CollectionConfiguration> {
    let content = fs::read_to_string(path).map_err(|error| error.to_string())?;
    if content.starts_with("schema_version,") {
        let mut configurations = parse_collection_configurations(&content)?;
        if configurations.len() != 1 {
            return Err(format!(
                "{}: expected one account configuration.",
                path.display()
            ));
        }
        let mut configuration = configurations.remove(0);
        configuration.source_filename = source_filename;
        return Ok(configuration);
    }
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(b';')
        .trim(csv::Trim::All)
        .from_reader(content.as_bytes());
    let headers = reader.headers().map_err(|error| error.to_string())?.clone();
    let column = |name: &str| headers.iter().position(|value| value == name);
    if column("flex_query_id").is_some() && column("api_key").is_some() {
        return Err(format!(
            "{}: flex_query_id and legacy api_key cannot both be present.",
            path.display()
        ));
    }
    let query_id_column = if column("flex_query_id").is_some() {
        "flex_query_id"
    } else {
        "api_key"
    };
    for required in ["portfolio", "portfolio_type", "flex_query"] {
        if column(required).is_none() {
            return Err(format!("{}: missing {required} column.", path.display()));
        }
    }
    let mut account = None;
    let mut account_type = None;
    let mut query_ids = BTreeMap::new();
    let mut uuid = None;
    let mut token = None;
    let mut query_min_dates = BTreeMap::new();
    for (row_index, row) in reader.records().enumerate() {
        let row =
            row.map_err(|error| format!("{} row {}: {error}", path.display(), row_index + 2))?;
        let value = |name: &str| {
            column(name)
                .and_then(|position| row.get(position))
                .unwrap_or("")
                .trim()
        };
        let account_value = value("portfolio");
        let type_value = value("portfolio_type");
        let query = value("flex_query");
        let id = (!value(query_id_column).is_empty())
            .then(|| value(query_id_column).parse::<u64>())
            .transpose()
            .map_err(|_| {
                format!(
                    "{} row {}: flex_query_id must be a positive Flex Query ID.",
                    path.display(),
                    row_index + 2
                )
            })?;
        if account_value.is_empty()
            || !matches!(type_value, "live" | "paper")
            || !ibkr_flex_core::FLEX_QUERY_TYPES.contains(&query)
            || id == Some(0)
        {
            return Err(format!(
                "{} row {}: invalid configuration.",
                path.display(),
                row_index + 2
            ));
        }
        if account
            .replace(account_value.to_owned())
            .as_deref()
            .is_some_and(|current| current != account_value)
            || account_type
                .replace(type_value.to_owned())
                .as_deref()
                .is_some_and(|current| current != type_value)
            || query_ids.insert(query.to_owned(), id).is_some()
        {
            return Err(format!(
                "{} row {}: inconsistent account or duplicate Flex Query.",
                path.display(),
                row_index + 2
            ));
        }
        if let Some(position) = column("uuid") {
            let value = row.get(position).unwrap_or("").trim();
            if !value.is_empty() {
                uuid = Some(value.to_owned());
            }
        }
        if let Some(position) = column("flex_token") {
            let value = row.get(position).unwrap_or("").trim();
            if !value.is_empty() {
                token = Some(value.to_owned());
            }
        }
        if let Some(position) = column("min_date") {
            let value = row.get(position).unwrap_or("").trim();
            if !value.is_empty() {
                parse_min_date(value, &format!("{} row {}", path.display(), row_index + 2))?;
                query_min_dates.insert(query.to_owned(), value.to_owned());
            }
        }
        if let Some(position) = column("is_flex_token") {
            let value = row.get(position).unwrap_or("").trim();
            if !value.is_empty() && !matches!(value, "yes" | "no") {
                return Err(format!(
                    "{} row {}: is_flex_token must be yes or no.",
                    path.display(),
                    row_index + 2
                ));
            }
            if token.is_some() && value == "no" {
                return Err(format!(
                    "{} row {}: is_flex_token cannot be no when flex_token is supplied.",
                    path.display(),
                    row_index + 2
                ));
            }
        }
    }
    Ok(ibkr_flex_core::CollectionConfiguration {
        uuid: uuid.unwrap_or_else(new_uuid),
        source_filename,
        account: account.ok_or("Configuration CSV has no row.")?,
        account_type: account_type.ok_or("Configuration CSV has no row.")?,
        query_min_dates,
        flex_token: token,
        query_ids,
    })
}

fn config_build(options: &[String]) -> Result<()> {
    const BUILD_OPTIONS: &[&str] = &["--input", "--output", "--vault-file", "--passphrase-env"];
    if !positional_args(options, BUILD_OPTIONS)?.is_empty() {
        return Err("Unexpected argument for config build.".to_owned());
    }
    let input = PathBuf::from(option(options, "--input").unwrap_or("conf/flex-queries/input"));
    let output = PathBuf::from(option(options, "--output").unwrap_or("conf/flex-queries/output"));
    let vault = config_vault(options)?;
    let passphrase = vault_passphrase(options)?;
    let known: BTreeMap<_, _> = collection_store::load(&vault, &passphrase)?
        .into_iter()
        .filter(|configuration| !configuration.source_filename.is_empty())
        .map(|configuration| (configuration.source_filename.clone(), configuration))
        .collect();
    fs::create_dir_all(&output).map_err(|error| error.to_string())?;
    for entry in fs::read_dir(&input).map_err(|error| error.to_string())? {
        let path = entry.map_err(|error| error.to_string())?.path();
        if path.extension().and_then(|value| value.to_str()) != Some("csv") {
            continue;
        }
        let filename = path
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or("Invalid input filename.")?
            .to_owned();
        let content = fs::read_to_string(&path).map_err(|error| error.to_string())?;
        let delimiter = if content.lines().next().unwrap_or_default().contains(';') {
            b';'
        } else {
            b','
        };
        let mut reader = csv::ReaderBuilder::new()
            .delimiter(delimiter)
            .trim(csv::Trim::All)
            .from_reader(content.as_bytes());
        let headers = reader.headers().map_err(|error| error.to_string())?.clone();
        for required in ["portfolio", "portfolio_type", "flex_query"] {
            if !headers.iter().any(|value| value == required) {
                return Err(format!("{}: missing {required} column.", path.display()));
            }
        }
        let column = |name: &str| headers.iter().position(|value| value == name);
        if column("flex_query_id").is_some() && column("api_key").is_some() {
            return Err(format!(
                "{}: flex_query_id and legacy api_key cannot both be present.",
                path.display()
            ));
        }
        let query_id_column = if column("flex_query_id").is_some() {
            "flex_query_id"
        } else {
            "api_key"
        };
        let index = |name: &str| column(name).expect("required column");
        let mut account = None;
        let mut account_type = None;
        let mut query_ids = BTreeMap::new();
        let mut supplied_uuid = None;
        let mut token = None;
        let mut query_min_dates = BTreeMap::new();
        for (row_index, row) in reader.records().enumerate() {
            let row =
                row.map_err(|error| format!("{} row {}: {error}", path.display(), row_index + 2))?;
            let account_value = row.get(index("portfolio")).unwrap_or("").trim();
            let type_value = row.get(index("portfolio_type")).unwrap_or("").trim();
            let query = row.get(index("flex_query")).unwrap_or("").trim();
            let id = column(query_id_column)
                .and_then(|position| row.get(position))
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::parse::<u64>)
                .transpose()
                .map_err(|_| {
                    format!(
                        "{} row {}: flex_query_id must be a positive Flex Query ID.",
                        path.display(),
                        row_index + 2
                    )
                })?;
            if account_value.is_empty()
                || !matches!(type_value, "live" | "paper")
                || !ibkr_flex_core::FLEX_QUERY_TYPES.contains(&query)
                || id == Some(0)
            {
                return Err(format!(
                    "{} row {}: invalid account, account_type, Flex Query, or ID.",
                    path.display(),
                    row_index + 2
                ));
            }
            if account
                .replace(account_value.to_owned())
                .as_deref()
                .is_some_and(|value| value != account_value)
                || account_type
                    .replace(type_value.to_owned())
                    .as_deref()
                    .is_some_and(|value| value != type_value)
                || query_ids.insert(query.to_owned(), id).is_some()
            {
                return Err(format!(
                    "{} row {}: inconsistent account or duplicate Flex Query.",
                    path.display(),
                    row_index + 2
                ));
            }
            if let Some(position) = column("uuid") {
                let value = row.get(position).unwrap_or("").trim();
                if !value.is_empty() {
                    supplied_uuid = Some(value.to_owned());
                }
            }
            if let Some(position) = column("flex_token") {
                let value = row.get(position).unwrap_or("").trim();
                if !value.is_empty() {
                    token = Some(value.to_owned());
                }
            }
            if let Some(position) = column("min_date") {
                let value = row.get(position).unwrap_or("").trim();
                if !value.is_empty() {
                    parse_min_date(value, &format!("{} row {}", path.display(), row_index + 2))?;
                    query_min_dates.insert(query.to_owned(), value.to_owned());
                }
            }
        }
        let configuration = known.get(&filename).cloned().unwrap_or_else(|| {
            ibkr_flex_core::CollectionConfiguration {
                uuid: supplied_uuid.unwrap_or_else(new_uuid),
                source_filename: filename.clone(),
                account: account.unwrap_or_default(),
                account_type: account_type.unwrap_or_default(),
                query_min_dates,
                flex_token: token,
                query_ids,
            }
        });
        let output_file = output.join(&filename);
        if output_file.exists()
            && !confirm(&format!("Overwrite {}?", output_file.display()), false)?
        {
            continue;
        }
        fs::write(
            &output_file,
            export_collection_configurations(&[configuration])?,
        )
        .map_err(|error| error.to_string())?;
        println!("Generated: {}", output_file.display());
    }
    Ok(())
}

fn new_uuid() -> String {
    let value = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("current time")
        .as_nanos()
        ^ u128::from(std::process::id());
    format!(
        "{:08x}-{:04x}-4{:03x}-8{:03x}-{:012x}",
        value >> 96,
        (value >> 80) & 0xffff,
        (value >> 64) & 0x0fff,
        (value >> 48) & 0x0fff,
        value & 0xffffffffffff
    )
}

fn config_import(file: &str, options: &[String]) -> Result<()> {
    if !positional_args(options, CONFIG_IMPORT_OPTIONS)?.is_empty() {
        return Err("Unexpected argument for config import.".to_owned());
    }
    let vault = config_vault(options)?;
    let passphrase = vault_passphrase(options)?;
    let mut imported = parse_collection_configurations(
        &fs::read_to_string(file).map_err(|error| error.to_string())?,
    )?;
    let existing = collection_store::load(&vault, &passphrase)?;
    let source_filename = Path::new(file)
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or("Invalid configuration filename.")?
        .to_owned();
    for configuration in &mut imported {
        configuration.source_filename = source_filename.clone();
    }
    validate_unique_flex_queries(&imported)?;
    imported.retain(|configuration| {
        !existing
            .iter()
            .any(|current| current.uuid == configuration.uuid)
    });
    if imported.is_empty() {
        println!("No new configuration to import.");
        return Ok(());
    }
    let strategy = match option(options, "--strategy") {
        Some("merge") => SynchronizationStrategy::Merge,
        Some("replace") => {
            return Err("Replacing existing store configurations is not supported.".to_owned());
        }
        Some(_) => return Err("--strategy must be merge or replace.".to_owned()),
        None => match choose(
            "Strategy",
            &[
                "merge — keep absent UUIDs".to_owned(),
                "replace — remove absent UUIDs".to_owned(),
                "cancel".to_owned(),
            ],
        )? {
            0 => SynchronizationStrategy::Merge,
            1 => return Err("Replacing existing store configurations is not supported.".to_owned()),
            _ => return Ok(()),
        },
    };
    let non_interactive = option(options, "--strategy").is_some();
    for configuration in &mut imported {
        if configuration.flex_token.is_none()
            && !existing
                .iter()
                .any(|current| current.uuid == configuration.uuid && current.flex_token.is_some())
        {
            if non_interactive {
                return Err(format!(
                    "Missing Flex token for {}; complete the CSV or use interactive mode.",
                    configuration.account
                ));
            }
            let token = secret_prompt(&format!(
                "Flex token for {} (leave blank to skip)",
                configuration.account
            ))?;
            configuration.flex_token = (!token.is_empty()).then_some(token);
        }
    }
    let preview = preview_synchronization(&existing, &imported, strategy)?;
    println!(
        "Summary: {} created, {} modified, {} deleted, {} unchanged, {} missing token(s), {} modified token(s).",
        preview.creations.len(),
        preview.modifications.len(),
        preview.deletions.len(),
        preview.unchanged.len(),
        preview.missing_tokens.len(),
        preview.modified_tokens.len()
    );
    let confirmed = match option(options, "--strategy") {
        Some(_) => option(options, "--confirm") == Some("APPLY"),
        None => confirm("Apply these changes?", false)?,
    };
    if !confirmed {
        return Err("Import cancelled; no changes were applied.".to_owned());
    }
    collection_store::apply(&vault, &passphrase, &imported, strategy)?;
    println!("Configurations imported atomically.");
    Ok(())
}

fn config_export(file: &str, options: &[String]) -> Result<()> {
    if !positional_args(options, CONFIG_EXPORT_OPTIONS)?.is_empty() {
        return Err("Unexpected argument for config export.".to_owned());
    }
    let vault = config_vault(options)?;
    let passphrase = vault_passphrase(options)?;
    let content = export_collection_configurations(&collection_store::load(&vault, &passphrase)?)?;
    fs::write(file, content).map_err(|error| error.to_string())?;
    println!("Configurations exported without Flex tokens: {file}");
    Ok(())
}

fn config_yaml_import(file: &str, options: &[String]) -> Result<()> {
    if !positional_args(options, CONFIG_YAML_OPTIONS)?.is_empty() {
        return Err("Unexpected argument for config yaml import.".to_owned());
    }
    let vault = config_vault(options)?;
    let passphrase = vault_passphrase(options)?;
    let configuration = ibkr_flex_core::parse_yaml_configuration(
        &fs::read_to_string(file).map_err(|error| error.to_string())?,
    )?;
    replace_yaml_configuration(&vault, &passphrase, &configuration)?;
    println!("YAML configuration imported atomically: {file}");
    Ok(())
}

/// Persists the exchange document and its local download projection together.
/// The derived key is a stable Store address built from public aliases, not an
/// IBKR or Keronext identifier.
fn replace_yaml_configuration(
    vault: &EncryptedVault,
    passphrase: &str,
    configuration: &ibkr_flex_core::YamlConfiguration,
) -> Result<()> {
    let (configurations, rules) = yaml_download_projection(configuration)?;
    let mut snapshot = vault
        .snapshot(passphrase)
        .map_err(|_| "The store could not be unlocked.".to_owned())?;
    let mut stored_configuration = configuration.clone();
    for workspace in stored_configuration.workspaces.values_mut() {
        for portfolio in &mut workspace.portfolios {
            portfolio.flex_token = None;
        }
    }
    yaml_store::replace_in_snapshot(&mut snapshot, &stored_configuration)?;
    collection_store::apply_to_snapshot(
        &mut snapshot,
        &configurations,
        SynchronizationStrategy::Replace,
    )?;
    workspace_store::replace_rules_in_snapshot(
        &mut snapshot,
        ibkr_flex_core::WorkspaceResolutionStrategy::FirstMatch,
        &rules,
    )?;
    vault
        .replace_snapshot(snapshot, passphrase)
        .map_err(|_| "The store could not be replaced atomically.".to_owned())
}

fn yaml_download_projection(
    configuration: &ibkr_flex_core::YamlConfiguration,
) -> Result<(
    Vec<ibkr_flex_core::CollectionConfiguration>,
    Vec<ibkr_flex_core::WorkspaceRule>,
)> {
    let mut configurations = Vec::new();
    let mut rules = Vec::new();
    for (workspace, value) in &configuration.workspaces {
        for portfolio in &value.portfolios {
            let address = format!("{workspace}:{}", portfolio.alias);
            let source_filename = format!("{workspace}--{}.yaml", portfolio.alias);
            configurations.push(ibkr_flex_core::CollectionConfiguration {
                uuid: address,
                source_filename: source_filename.clone(),
                account: portfolio.alias.clone(),
                account_type: portfolio.portfolio_type.clone(),
                query_min_dates: BTreeMap::new(),
                flex_token: portfolio.flex_token.clone(),
                query_ids: portfolio
                    .flex_queries
                    .iter()
                    .map(|(kind, id)| (kind.clone(), Some(*id)))
                    .collect(),
            });
            rules.push(ibkr_flex_core::WorkspaceRule {
                workspace: workspace.clone(),
                path: value.path.clone(),
                portfolio_file: source_filename,
            });
        }
    }
    validate_unique_flex_queries(&configurations)?;
    validate_workspace_rule_paths(&rules)?;
    Ok((configurations, rules))
}

fn config_yaml_export(file: &str, options: &[String]) -> Result<()> {
    if !positional_args(options, CONFIG_YAML_EXPORT_OPTIONS)?.is_empty() {
        return Err("Unexpected argument for config yaml export.".to_owned());
    }
    let vault = config_vault(options)?;
    let passphrase = vault_passphrase(options)?;
    let configuration = yaml_configuration_for_export(
        &vault,
        &passphrase,
        options
            .iter()
            .any(|option| option == "--include-flex-tokens"),
    )?;
    let content = ibkr_flex_core::export_yaml_configuration(&configuration)?;
    fs::write(file, content).map_err(|error| error.to_string())?;
    println!("YAML configuration exported: {file}");
    Ok(())
}

fn yaml_configuration_for_export(
    vault: &EncryptedVault,
    passphrase: &str,
    include_flex_tokens: bool,
) -> Result<ibkr_flex_core::YamlConfiguration> {
    let mut configuration = yaml_store::load(vault, passphrase)?;
    let tokens = include_flex_tokens
        .then(|| collection_store::load(vault, passphrase))
        .transpose()?
        .unwrap_or_default()
        .into_iter()
        .filter_map(|item| item.flex_token.map(|token| (item.uuid, token)))
        .collect::<BTreeMap<_, _>>();
    for (workspace, value) in &mut configuration.workspaces {
        for portfolio in &mut value.portfolios {
            portfolio.flex_token = include_flex_tokens
                .then(|| {
                    tokens
                        .get(&format!("{workspace}:{}", portfolio.alias))
                        .cloned()
                })
                .flatten();
        }
    }
    Ok(configuration)
}

fn config_complete_tokens(options: &[String]) -> Result<()> {
    if !positional_args(options, CONFIG_COMPLETE_TOKENS_OPTIONS)?.is_empty() {
        return Err("Unexpected argument for config complete-tokens.".to_owned());
    }
    let vault = config_vault(options)?;
    let passphrase = vault_passphrase(options)?;
    complete_missing_tokens(&vault, &passphrase)
}

async fn interactive(args: &[String]) -> Result<()> {
    if !positional_args(args, INTERACTIVE_OPTIONS)?.is_empty() {
        return Err("Unexpected argument for the interactive menu.".to_owned());
    }
    let vault_path = option(args, "--vault-file")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let value =
                prompt(&format!("Vault file (default {DEFAULT_VAULT_FILE})")).unwrap_or_default();
            if value.is_empty() {
                PathBuf::from(DEFAULT_VAULT_FILE)
            } else {
                PathBuf::from(value)
            }
        });
    let vault = EncryptedVault::new(&vault_path);
    let passphrase = if vault_path.exists() {
        existing_passphrase(&vault)?
    } else {
        if !confirm(
            &format!("Create encrypted vault at {}?", vault_path.display()),
            false,
        )? {
            return Err("Vault creation cancelled.".to_owned());
        }
        let passphrase = secret_prompt("New IBKR vault password (hidden)")?;
        if passphrase != secret_prompt("Confirm IBKR vault password (hidden)")? {
            return Err("Vault passwords do not match.".to_owned());
        }
        vault
            .initialize(&passphrase)
            .map_err(|_| "The vault could not be created.".to_owned())?;
        println!("Encrypted vault created: {}", vault_path.display());
        passphrase
    };
    match yaml_store::load(&vault, &passphrase) {
        Ok(_) => {}
        Err(error) if error == "No YAML configuration is stored." => {
            println!("No YAML configuration is stored; import one from the menu.");
        }
        Err(error) => return Err(error),
    }
    loop {
        println!("\nIBKR Flex — menu");
        let action = choose(
            "Choice",
            &INTERACTIVE_MENU_ITEMS
                .iter()
                .map(|item| (*item).to_owned())
                .collect::<Vec<_>>(),
        )?;
        match action {
            0 => {
                let credentials = vault
                    .unlock(&passphrase)
                    .map_err(|_| "Incorrect password or unreadable vault.".to_owned())?;
                let configurations = collection_store::load_metadata(&vault, &passphrase)?;
                let (strategy, rules) = workspace_store::load_rules(&vault, &passphrase)?;
                download_missing_months_interactive(
                    &vault,
                    &passphrase,
                    &credentials,
                    &configurations,
                    strategy,
                    &rules,
                )
                .await?
            }
            1 => interactive_yaml_import(&vault, &passphrase)?,
            2 => interactive_yaml_export(&vault, &passphrase)?,
            3 => complete_missing_tokens(&vault, &passphrase)?,
            4 => replace_existing_flex_token(&vault, &passphrase)?,
            5 => {
                let configurations = collection_store::load(&vault, &passphrase)?;
                let (strategy, rules) = workspace_store::load_rules(&vault, &passphrase)?;
                print_configurations(&configurations)?;
                print_workspace_resolution(&configurations, strategy, &rules)?;
            }
            6 => interactive_validate(),
            7 => return Ok(()),
            _ => unreachable!("choice is validated"),
        }
    }
}

fn interactive_yaml_import(vault: &EncryptedVault, passphrase: &str) -> Result<()> {
    let path = prompt("YAML configuration file (default conf/flex-queries/configuration.yaml)")?;
    let file = if path.is_empty() {
        "conf/flex-queries/configuration.yaml"
    } else {
        &path
    };
    let configuration = ibkr_flex_core::parse_yaml_configuration(
        &fs::read_to_string(file).map_err(|error| error.to_string())?,
    )?;
    replace_yaml_configuration(vault, passphrase, &configuration)?;
    println!("YAML configuration imported atomically: {file}");
    Ok(())
}

fn interactive_yaml_export(vault: &EncryptedVault, passphrase: &str) -> Result<()> {
    let path = prompt("YAML output file (default conf/flex-queries/configuration.yaml)")?;
    let file = if path.is_empty() {
        "conf/flex-queries/configuration.yaml"
    } else {
        &path
    };
    if Path::new(file).exists() && !confirm(&format!("Overwrite {file}?"), false)? {
        return Ok(());
    }
    let include_flex_tokens = confirm("Include Flex tokens in the YAML export?", false)?;
    let configuration = yaml_configuration_for_export(vault, passphrase, include_flex_tokens)?;
    fs::write(
        file,
        ibkr_flex_core::export_yaml_configuration(&configuration)?,
    )
    .map_err(|error| error.to_string())?;
    println!("YAML configuration exported: {file}");
    Ok(())
}

fn interactive_validate() {
    let file = match prompt("CSV file path") {
        Ok(value) if !value.is_empty() => value,
        Ok(_) => {
            eprintln!("Validation skipped: a CSV file path is required.");
            return;
        }
        Err(error) => {
            eprintln!("Validation skipped: {error}");
            return;
        }
    };
    let query_type = match prompt("Flex Query type (for example cash or trades)") {
        Ok(value) if !value.is_empty() => value,
        Ok(_) => {
            eprintln!("Validation skipped: a Flex Query type is required.");
            return;
        }
        Err(error) => {
            eprintln!("Validation skipped: {error}");
            return;
        }
    };
    if let Err(error) = validate(&[file, "--type".to_owned(), query_type]) {
        eprintln!("Validation failed: {error}");
    }
}

fn interactive_import_directory(vault: &EncryptedVault, passphrase: &str) -> Result<()> {
    let path = prompt("Configuration directory (default conf/flex-queries/input)")?;
    let directory = if path.is_empty() {
        "conf/flex-queries/input"
    } else {
        &path
    };
    sync_directory(vault, passphrase, directory, None)
}

fn interactive_export(vault: &EncryptedVault, passphrase: &str) -> Result<()> {
    let path = prompt("Output directory (default conf/flex-queries/output)")?;
    let output = PathBuf::from(if path.is_empty() {
        "conf/flex-queries/output"
    } else {
        &path
    });
    if output.exists() && confirm("Clear output directory before export?", false)? {
        fs::remove_dir_all(&output).map_err(|error| error.to_string())?;
    }
    let include_flex_tokens = confirm("Export Flex tokens?", false)?;
    fs::create_dir_all(&output).map_err(|error| error.to_string())?;
    for configuration in collection_store::load(vault, passphrase)? {
        let filename = if configuration.source_filename.is_empty() {
            format!("{}.csv", configuration.uuid)
        } else {
            configuration.source_filename.clone()
        };
        let destination = output.join(filename);
        if destination.exists()
            && !confirm(&format!("Overwrite {}?", destination.display()), false)?
        {
            continue;
        }
        fs::write(
            &destination,
            export_collection_configurations_with_flex_tokens(
                &[configuration],
                include_flex_tokens,
            )?,
        )
        .map_err(|error| error.to_string())?;
        println!("Exported: {}", destination.display());
    }
    Ok(())
}

async fn download_missing_months_interactive<C: CredentialStore>(
    vault: &EncryptedVault,
    passphrase: &str,
    credentials: &C,
    configurations: &[ibkr_flex_core::CollectionConfiguration],
    strategy: ibkr_flex_core::WorkspaceResolutionStrategy,
    rules: &[ibkr_flex_core::WorkspaceRule],
) -> Result<()> {
    if rules.is_empty() {
        return Err("No workspace rule is configured.".to_owned());
    }
    let available_query_types = configurations
        .iter()
        .flat_map(|configuration| configuration.query_ids.keys().cloned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let mut query_type_choices = vec!["ALL configured Flex Query types".to_owned()];
    query_type_choices.extend(available_query_types.clone());
    let selected_query_type = choose("Flex Query type to download", &query_type_choices)?
        .checked_sub(1)
        .map(|index| available_query_types[index].clone());
    println!(
        "Downloading: {}",
        selected_query_type
            .as_deref()
            .unwrap_or("all configured Flex Query types")
    );
    let mut inventory = workspace_inventory(configurations, strategy, rules)?;
    let mut request_sent = false;
    'portfolios: for configuration in configurations {
        let query_types = configured_query_types(configuration, selected_query_type.as_deref());
        if query_types.is_empty() {
            continue;
        }
        let destinations =
            ibkr_flex_core::resolve_workspaces(rules, &configuration.source_filename, strategy)?;
        let query_periods = query_types
            .iter()
            .map(|query_type| {
                let min_date = configuration
                    .query_min_dates
                    .get(query_type)
                    .map(|value| {
                        parse_min_date(
                            value,
                            &format!(
                                "Stored configuration for {}/{}",
                                configuration.account, query_type
                            ),
                        )
                    })
                    .transpose()?;
                Ok((query_type.clone(), monthly_download_periods(min_date)))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        println!(
            "Portfolio: {}\nFlex Queries: {}\nMinimum download dates:\n{}\nWorkspaces:",
            configuration.account,
            query_types.join(", "),
            query_types
                .iter()
                .map(|query_type| format!(
                    "- {query_type}: {}",
                    configuration
                        .query_min_dates
                        .get(query_type)
                        .map(String::as_str)
                        .unwrap_or("not configured")
                ))
                .collect::<Vec<_>>()
                .join("\n")
        );
        if destinations.is_empty() {
            println!("- <none>");
            eprintln!(
                "No workspace is resolved for {}; this portfolio will not be downloaded.",
                configuration.account
            );
            continue;
        }
        for rule in &destinations {
            let report_directory = workspace_store::resolve_path(&rule.path)?
                .join(&configuration.account)
                .join("flex");
            println!(
                "- {}\n  Flex reports counted in: {}",
                rule.workspace,
                report_directory.display()
            );
        }
        if query_periods.values().all(Vec::is_empty) {
            println!("No closed month is eligible under the configured minimum date.");
            continue;
        }
        let mut expected_reports = 0usize;
        let mut missing_report_destinations = 0usize;
        let mut missing_by_query_and_workspace = BTreeMap::<(String, String), Vec<String>>::new();
        for query_type in &query_types {
            let periods = &query_periods[query_type];
            expected_reports += periods.len() * destinations.len();
            for preview_period in periods {
                let month = format!(
                    "{:04}{:02}",
                    preview_period.start.year(),
                    preview_period.start.month()
                );
                let missing_workspaces = destinations
                    .iter()
                    .filter(|rule| {
                        !inventory.available.contains(&crate::inventory::MonthlyKey {
                            workspace: rule.workspace.clone(),
                            portfolio: configuration.account.clone(),
                            query_type: query_type.clone(),
                            month: month.clone(),
                        })
                    })
                    .map(|rule| rule.workspace.as_str())
                    .collect::<Vec<_>>();
                if !missing_workspaces.is_empty() {
                    missing_report_destinations += missing_workspaces.len();
                    for workspace in &missing_workspaces {
                        missing_by_query_and_workspace
                            .entry((query_type.clone(), (*workspace).to_owned()))
                            .or_default()
                            .push(month.clone());
                    }
                }
            }
            let available_reports = expected_reports.saturating_sub(missing_report_destinations);
            println!(
                "Inventory before download (eligible closed months, up to 12): {available_reports} valid report/month file(s) found, {missing_report_destinations} missing."
            );
            if missing_report_destinations == 0 {
                println!("Nothing needs to be downloaded for this portfolio.");
            } else {
                println!(
                    "Missing reports ({missing_report_destinations}), by Flex Query and workspace:"
                );
                for ((query_type, workspace), months) in &missing_by_query_and_workspace {
                    let query_id = configuration
                        .query_ids
                        .get(query_type)
                        .expect("inventory query type comes from configuration");
                    println!(
                        "- {} (Flex Query {}) / {workspace}: {} month(s): {}",
                        format_query_type(query_type),
                        query_id
                            .map(|value| value.to_string())
                            .unwrap_or_else(|| "not configured".to_owned()),
                        months.len(),
                        months.join(", ")
                    );
                }
            }
            let token = match flex_token(credentials, configuration) {
                Ok(token) => token,
                Err(_) => {
                    eprintln!(
                        "WARNING No Flex token is registered; skipping this portfolio without offering GO."
                    );
                    continue;
                }
            };
            match choose(
                "Action",
                &["GO".to_owned(), "SKIP".to_owned(), "QUIT".to_owned()],
            )? {
                0 => {}
                1 => continue,
                2 => break,
                _ => unreachable!(),
            }
            for query_type in &query_types {
                let Some(query_id) = configuration.query_ids.get(query_type).copied().flatten()
                else {
                    eprintln!(
                        "WARNING {} has no Flex Query ID; {query_type} cannot be downloaded.",
                        configuration.account
                    );
                    continue;
                };
                'query_months: for period in &query_periods[query_type] {
                    let month = format!("{:04}{:02}", period.start.year(), period.start.month());
                    if destinations.iter().all(|rule| {
                        inventory.available.contains(&crate::inventory::MonthlyKey {
                            workspace: rule.workspace.clone(),
                            portfolio: configuration.account.clone(),
                            query_type: query_type.clone(),
                            month: month.clone(),
                        })
                    }) {
                        continue;
                    }
                    loop {
                        if request_sent {
                            tokio::time::sleep(Duration::from_secs(2)).await;
                        }
                        request_sent = true;
                        match download_and_distribute(
                            query_type,
                            query_id.to_string(),
                            token.clone(),
                            destinations.clone(),
                            &configuration.account,
                            period,
                        )
                        .await
                        {
                            Ok(()) => {
                                inventory = workspace_inventory(configurations, strategy, rules)?;
                                break;
                            }
                            Err(error) => {
                                if is_statement_unavailable(&error) {
                                    let updated_min_date =
                                        min_date_after_unavailable_statement(period);
                                    if collection_store::advance_query_min_date(
                                        vault,
                                        passphrase,
                                        &configuration.uuid,
                                        query_type,
                                        &updated_min_date,
                                    )? {
                                        eprintln!(
                                            "INFO {query_type} {month}: the Store minimum download date was advanced to {updated_min_date}."
                                        );
                                    }
                                    eprintln!(
                                        "INFO {query_type} {month}: IBKR reports no statement; older months for this Flex Query will be skipped."
                                    );
                                    break 'query_months;
                                }
                                eprintln!("{query_type} {month}: {error}");
                                if !confirm("Retry this portfolio after an error?", false)? {
                                    continue 'portfolios;
                                }
                                let seconds = prompt("Wait how many seconds before retry")?
                                    .parse::<u64>()
                                    .map_err(|_| {
                                        "Wait time must be a whole number of seconds.".to_owned()
                                    })?;
                                tokio::time::sleep(Duration::from_secs(seconds)).await;
                            }
                        }
                    }
                }
            }
        }
    }
    inventory = workspace_inventory(configurations, strategy, rules)?;
    let duplicate_warnings = inventory.duplicate_warnings();
    println!(
        "Monthly inventory after download: {} available unit(s), {} issue(s), {} duplicate warning(s).",
        inventory.available.len(),
        inventory.issues.len(),
        duplicate_warnings.len()
    );
    for warning in duplicate_warnings {
        eprintln!("WARNING {warning}");
    }
    Ok(())
}

fn is_statement_unavailable(error: &str) -> bool {
    error.trim() == "IBKR SendRequest : Statement is not available."
}

fn configured_query_types(
    configuration: &ibkr_flex_core::CollectionConfiguration,
    selected_query_type: Option<&str>,
) -> Vec<String> {
    configuration
        .query_ids
        .keys()
        .filter(|query_type| selected_query_type.is_none_or(|selected| selected == *query_type))
        .cloned()
        .collect()
}

fn complete_missing_tokens(vault: &EncryptedVault, passphrase: &str) -> Result<()> {
    let mut configurations = collection_store::load(vault, passphrase)?;
    if configurations.is_empty() {
        return Err(
            "No configuration in the store. Import the configuration CSV before completing Flex tokens."
                .to_owned(),
        );
    }
    for configuration in configurations
        .iter_mut()
        .filter(|configuration| configuration.flex_token.is_none())
    {
        let token = secret_prompt(&format!(
            "Flex token for {} (leave blank to skip)",
            configuration.account
        ))?;
        configuration.flex_token = (!token.is_empty()).then_some(token);
    }
    collection_store::apply(
        vault,
        passphrase,
        &configurations,
        SynchronizationStrategy::Merge,
    )?;
    println!("Missing Flex tokens completed.");
    Ok(())
}

fn replace_existing_flex_token(vault: &EncryptedVault, passphrase: &str) -> Result<()> {
    let mut configurations = collection_store::load(vault, passphrase)?;
    let candidates = configurations
        .iter()
        .filter(|configuration| configuration.flex_token.is_some())
        .map(|configuration| {
            format!(
                "{} ({})",
                configuration.account, configuration.source_filename
            )
        })
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        println!("No existing Flex token can be replaced; use Complete missing Flex tokens.");
        return Ok(());
    }
    let selected = choose(
        "Configuration whose Flex token will be replaced",
        &candidates,
    )?;
    let uuid = configurations
        .iter_mut()
        .filter(|configuration| configuration.flex_token.is_some())
        .nth(selected)
        .expect("choice comes from existing-token configurations")
        .uuid
        .clone();
    let account = configurations
        .iter()
        .find(|configuration| configuration.uuid == uuid)
        .expect("selected configuration still exists")
        .account
        .clone();
    if !confirm(
        &format!("Replace the existing Flex token for {account}?"),
        false,
    )? {
        println!("Flex token replacement cancelled; no changes were applied.");
        return Ok(());
    }
    let token = secret_prompt("New IBKR Flex token (hidden; leave blank to cancel)")?;
    if token.is_empty() {
        println!("Flex token replacement cancelled; no changes were applied.");
        return Ok(());
    }
    replace_flex_token(&mut configurations, &uuid, token)?;
    collection_store::apply(
        vault,
        passphrase,
        &configurations,
        SynchronizationStrategy::Merge,
    )?;
    println!("Flex token replaced.");
    Ok(())
}

fn replace_flex_token(
    configurations: &mut [ibkr_flex_core::CollectionConfiguration],
    uuid: &str,
    token: String,
) -> Result<()> {
    let configuration = configurations
        .iter_mut()
        .find(|configuration| configuration.uuid == uuid)
        .ok_or_else(|| format!("Unknown configuration: {uuid}."))?;
    if configuration.flex_token.is_none() {
        return Err("No existing Flex token can be replaced for this configuration.".to_owned());
    }
    configuration.flex_token = Some(token);
    Ok(())
}

fn existing_passphrase(vault: &EncryptedVault) -> Result<String> {
    let passphrase = secret_prompt("IBKR vault password (hidden)")?;
    vault
        .references(&passphrase)
        .map_err(|_| "Incorrect password or unreadable vault.".to_owned())?;
    Ok(passphrase)
}

fn secret_prompt(label: &str) -> Result<String> {
    rpassword::prompt_password(format!("{label} : "))
        .map_err(|_| "Terminal input is unavailable.".to_owned())
}

fn prompt(label: &str) -> Result<String> {
    print!("{label} : ");
    io::stdout()
        .flush()
        .map_err(|_| "Terminal output is unavailable.".to_owned())?;
    let mut value = String::new();
    io::stdin()
        .read_line(&mut value)
        .map_err(|_| "Terminal input is unavailable.".to_owned())?;
    Ok(value.trim().to_owned())
}

/// Asks for a confirmation and makes the safe default visible in the prompt.
/// An empty response accepts `default`; any other value must be `yes` or `no`.
fn confirm(label: &str, default: bool) -> Result<bool> {
    let choices = if default { "yes/no" } else { "no/yes" };
    match prompt(&format!("{label} [{choices}]"))?.as_str() {
        "" => Ok(default),
        value if value.eq_ignore_ascii_case("yes") => Ok(true),
        value if value.eq_ignore_ascii_case("no") => Ok(false),
        _ => Err("Please answer yes or no.".to_owned()),
    }
}

fn choose(label: &str, values: &[String]) -> Result<usize> {
    for (index, value) in values.iter().enumerate() {
        println!("{}. {}", index + 1, value);
    }
    print!("{label} : ");
    io::stdout()
        .flush()
        .map_err(|_| "Terminal output is unavailable.")?;
    let mut input = String::new();
    io::stdin()
        .read_line(&mut input)
        .map_err(|_| "Terminal input is unavailable.")?;
    input
        .trim()
        .parse::<usize>()
        .ok()
        .and_then(|value| value.checked_sub(1))
        .filter(|index| *index < values.len())
        .ok_or_else(|| "Invalid choice.".to_owned())
}

fn config_vault(args: &[String]) -> Result<EncryptedVault> {
    let file = option(args, "--vault-file").ok_or("--vault-file is required.")?;
    Ok(EncryptedVault::new(file))
}

fn vault_passphrase(args: &[String]) -> Result<String> {
    let variable = option(args, "--passphrase-env").ok_or("--passphrase-env is required.")?;
    env::var(variable).map_err(|_| "Vault password environment variable is missing.".to_owned())
}

fn list(args: &[String]) -> Result<()> {
    match args {
        [resource, options @ ..] if resource == "flex" => list_flex(options),
        [resource, options @ ..] if resource == "workspaces" => list_workspaces(options),
        [resource, flag, workspace, options @ ..]
            if resource == "portfolios" && flag == "--workspace" =>
        {
            list_workspace_portfolios(workspace, options)
        }
        _ => Err("Usage: ibkr-flex-cli list flex".to_owned()),
    }
}

fn list_workspaces(args: &[String]) -> Result<()> {
    if !positional_args(args, LIST_OPTIONS)?.is_empty() {
        return Err("Unexpected argument for list workspaces.".to_owned());
    }
    let vault = config_vault(args)?;
    let passphrase = vault_passphrase(args)?;
    for workspace in workspace_store::load_workspaces(&vault, &passphrase)? {
        println!("{}: {}", workspace.name, workspace.root.display());
    }
    Ok(())
}

fn list_workspace_portfolios(workspace: &str, args: &[String]) -> Result<()> {
    if !positional_args(args, LIST_OPTIONS)?.is_empty() {
        return Err("Unexpected argument for list portfolios.".to_owned());
    }
    let vault = config_vault(args)?;
    let passphrase = vault_passphrase(args)?;
    for portfolio in workspace_store::load_portfolios(&vault, &passphrase)?
        .into_iter()
        .filter(|portfolio| portfolio.workspace == workspace)
    {
        println!(
            "{} ({}, Flex token: {})",
            portfolio.portfolio,
            portfolio.environment,
            if portfolio.flex_token.is_some() {
                "present"
            } else {
                "missing"
            }
        );
    }
    Ok(())
}

fn list_flex(args: &[String]) -> Result<()> {
    let positional = positional_args(args, LIST_OPTIONS)?;
    if !positional.is_empty() {
        return Err(format!(
            "Unexpected argument for list flex: {}.",
            positional[0]
        ));
    }
    let vault = config_vault(args)?;
    let passphrase = vault_passphrase(args)?;
    let configurations = collection_store::load(&vault, &passphrase)?;
    let (strategy, rules) = workspace_store::load_rules(&vault, &passphrase)?;
    print_configurations(&configurations)?;
    print_workspace_resolution(&configurations, strategy, &rules)
}

fn print_workspace_resolution(
    configurations: &[ibkr_flex_core::CollectionConfiguration],
    strategy: ibkr_flex_core::WorkspaceResolutionStrategy,
    rules: &[ibkr_flex_core::WorkspaceRule],
) -> Result<()> {
    println!("Workspace resolution strategy: {strategy:?}");
    if rules.is_empty() {
        println!("Workspace rules: none");
        return Ok(());
    }
    println!("Workspace rules (CSV order):");
    for rule in rules {
        println!(
            "- {}: {} | {}",
            rule.workspace, rule.path, rule.portfolio_file
        );
    }
    println!("Resolved destinations:");
    for configuration in configurations {
        let destinations =
            ibkr_flex_core::resolve_workspaces(rules, &configuration.source_filename, strategy)?;
        if destinations.is_empty() {
            println!("- {}: no workspace destination", configuration.account);
        } else {
            println!(
                "- {}: {}",
                configuration.account,
                destinations
                    .iter()
                    .map(|rule| rule.workspace.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
    Ok(())
}

fn print_configurations(configurations: &[ibkr_flex_core::CollectionConfiguration]) -> Result<()> {
    if configurations.is_empty() {
        return Err("No configuration in the store.".to_owned());
    }
    for configuration in configurations {
        // Intentional user-requested CLI display after the caller has unlocked
        // the local vault. This is stdout, not an application log; Flex tokens
        // and report contents are never written here.
        println!("Account: {}", configuration.account);
        println!("UUID: {}", configuration.uuid);
        println!("Account type: {}", configuration.account_type);
        println!(
            "Flex token: {}",
            if configuration.flex_token.is_some() {
                "present"
            } else {
                "missing"
            }
        );
        println!("Available Flex Queries:");
        for (query_type, query_id) in &configuration.query_ids {
            println!(
                "- {query_type}: {}",
                query_id
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "not configured".to_owned())
            );
        }
    }
    Ok(())
}

async fn fetch(args: &[String]) -> Result<()> {
    if option(args, "--workspace").is_some() {
        return fetch_workspace(args).await;
    }
    let query_type = args.first().ok_or("A Flex Query type is required.")?;
    if query_type.starts_with("--") {
        return Err("A Flex Query type is required.".to_owned());
    }
    let positional = positional_args(&args[1..], FETCH_OPTIONS)?;
    if !positional.is_empty() {
        return Err(format!("Unexpected argument for fetch: {}.", positional[0]));
    }
    let date_range = date_range(args)?;
    let uuid = option(args, "--uuid").ok_or("--uuid is required.")?;
    let vault = config_vault(args)?;
    let passphrase = vault_passphrase(args)?;
    let configuration = collection_store::load_metadata(&vault, &passphrase)?
        .into_iter()
        .find(|configuration| configuration.uuid == uuid)
        .ok_or_else(|| format!("Unknown configuration: {uuid}."))?;
    let query_id = configuration
        .query_ids
        .get(query_type)
        .ok_or_else(|| format!("Unknown Flex Query for {uuid}: {query_type}"))?
        .as_ref()
        .ok_or_else(|| format!("No Flex Query ID is configured for {uuid}: {query_type}."))?
        .to_string();
    let credentials = vault
        .unlock(&passphrase)
        .map_err(|_| "The store could not be unlocked.".to_owned())?;
    let token = flex_token(&credentials, &configuration)?;
    let (stored_strategy, rules) = workspace_store::load_rules(&vault, &passphrase)?;
    let strategy = option(args, "--resolution")
        .map(ibkr_flex_core::WorkspaceResolutionStrategy::parse)
        .transpose()?
        .unwrap_or(stored_strategy);
    let destinations =
        ibkr_flex_core::resolve_workspaces(&rules, &configuration.source_filename, strategy)?;
    if destinations.is_empty() {
        return Err(format!(
            "No workspace destination matches portfolio {}.",
            configuration.account
        ));
    }
    if option(args, "--root").is_some() {
        return Err("--root is not accepted when workspace rules are configured.".to_owned());
    }
    download_and_distribute(
        query_type,
        query_id,
        token,
        destinations,
        &configuration.account,
        &date_range,
    )
    .await
}

async fn download_and_distribute(
    query_type: &str,
    query_id: String,
    token: String,
    destinations: Vec<&ibkr_flex_core::WorkspaceRule>,
    portfolio: &str,
    date_range: &DateRange,
) -> Result<()> {
    let pending = destinations
        .into_iter()
        .map(|rule| match workspace_store::resolve_path(&rule.path) {
            Ok(root) => Ok((
                rule.workspace.as_str(),
                archive_destination(
                    root,
                    Some(portfolio.to_owned()),
                    query_type,
                    &query_id,
                    date_range,
                ),
            )),
            Err(error) => Err(format!("{}: {error}", rule.workspace)),
        })
        .collect::<Result<Vec<_>>>()?;
    if pending.iter().all(|(_, destination)| destination.exists()) {
        return Ok(());
    }
    let csv = download_report(&token, &query_id, date_range.start, date_range.end).await?;
    match validate_csv_bytes(csv.as_bytes(), Path::new("schemas/flex"), query_type) {
        Ok(result) => warn_if_schema_is_outdated(query_type, &result),
        Err(error) => {
            let saved = pending
                .iter()
                .map(|(workspace, destination)| {
                    format!(
                        "{workspace}: {}",
                        save_rejected_csv_in_workspace(destination, &csv, &error)
                    )
                })
                .collect::<Vec<_>>();
            return Err(saved.join("; "));
        }
    }
    let mut failures = Vec::new();
    for (workspace, destination) in pending {
        if destination.exists() {
            println!(
                "Report already present in {workspace}: {}",
                destination.display()
            );
            continue;
        }
        let result = fs::create_dir_all(destination.parent().expect("file has parent"))
            .and_then(|_| fs::write(&destination, &csv));
        match result {
            Ok(()) => println!("Report saved in {workspace}: {}", destination.display()),
            Err(error) => failures.push(format!("{workspace}: {error}")),
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "Partial workspace distribution failure: {}",
            failures.join("; ")
        ))
    }
}

async fn fetch_workspace(args: &[String]) -> Result<()> {
    if !positional_args(args, FETCH_OPTIONS)?.is_empty() {
        return Err(
            "Workspace fetch does not accept a query type; it downloads all configured queries."
                .to_owned(),
        );
    }
    let workspace_name = option(args, "--workspace").expect("checked above");
    if option(args, "--root").is_some() || option(args, "--uuid").is_some() {
        return Err("Workspace fetch uses the configured workspace path; --root and --uuid are not accepted.".to_owned());
    }
    let date_range = date_range(args)?;
    let vault = config_vault(args)?;
    let passphrase = vault_passphrase(args)?;
    let workspace = workspace_store::load_workspaces(&vault, &passphrase)?
        .into_iter()
        .find(|workspace| workspace.name == workspace_name)
        .ok_or_else(|| format!("Unknown workspace: {workspace_name}."))?;
    let selected = option(args, "--portfolio");
    let portfolios = workspace_store::load_portfolios(&vault, &passphrase)?
        .into_iter()
        .filter(|portfolio| portfolio.workspace == workspace_name)
        .filter(|portfolio| selected.is_none_or(|name| portfolio.portfolio == name))
        .collect::<Vec<_>>();
    if portfolios.is_empty() {
        return Err("No matching portfolio in the workspace.".to_owned());
    }
    let credentials = vault
        .unlock(&passphrase)
        .map_err(|_| "The store could not be unlocked.".to_owned())?;
    let mut summary = DownloadSummary::default();
    for portfolio in portfolios {
        let token = workspace_flex_token(&credentials, &portfolio)?;
        for (query_type, query_id) in &portfolio.query_ids {
            let result = download_and_archive(
                query_type,
                query_id.to_string(),
                token.clone(),
                workspace.root.clone(),
                Some(portfolio.portfolio.clone()),
                &date_range,
            )
            .await;
            summary.record(query_type, result);
        }
    }
    summary.print();
    if summary.failed.is_empty() {
        Ok(())
    } else {
        Err("One or more reports could not be downloaded.".to_owned())
    }
}

async fn download_and_archive(
    query_type: &str,
    query_id: String,
    token: String,
    root: PathBuf,
    configuration_path: Option<String>,
    date_range: &DateRange,
) -> Result<bool> {
    let destination = archive_destination(
        root,
        configuration_path.clone(),
        query_type,
        &query_id,
        date_range,
    );
    if destination.exists() {
        println!(
            "Report already present; download skipped: {}",
            destination.display()
        );
        return Ok(false);
    }
    let csv = download_report(&token, &query_id, date_range.start, date_range.end).await?;
    match validate_csv_bytes(csv.as_bytes(), Path::new("schemas/flex"), query_type) {
        Ok(result) => warn_if_schema_is_outdated(query_type, &result),
        Err(error) => return Err(save_rejected_csv_in_workspace(&destination, &csv, &error)),
    }
    fs::create_dir_all(destination.parent().expect("file has parent"))
        .map_err(|error| error.to_string())?;
    fs::write(&destination, csv).map_err(|error| error.to_string())?;
    println!("Report saved: {}", destination.display());
    Ok(true)
}

fn archive_destination(
    mut root: PathBuf,
    configuration_path: Option<String>,
    query_type: &str,
    query_id: &str,
    date_range: &DateRange,
) -> PathBuf {
    if let Some(configuration_id) = configuration_path {
        root.push(configuration_id);
    }
    root.push("flex");
    root.push(query_type);
    root.push(date_range.end.year().to_string());
    let query_type = format_query_type(query_type);
    root.push(format!(
        "flex.{query_id}.{query_type}.{}.{}.csv",
        date_range.start.strftime("%Y%m%d"),
        date_range.end.strftime("%Y%m%d"),
    ));
    root
}

fn warn_if_schema_is_outdated(query_type: &str, result: &crate::ValidationResult) {
    if !result.unknown_columns.is_empty() {
        eprintln!(
            "WARNING: downloaded {query_type} report contains unknown columns accepted in compatible mode: {}.",
            result.unknown_columns.join(", ")
        );
    }
    if result.schema_version != result.recommended_schema_version {
        eprintln!(
            "WARNING: downloaded {query_type} report matches schema v{}; v{} is the latest available version. Consider recreating the IBKR Flex Query.",
            result.schema_version, result.recommended_schema_version
        );
    }
}

#[cfg(test)]
fn save_rejected_csv_to(
    sandbox_root: &Path,
    csv: &str,
    portfolio: &str,
    query_type: &str,
    query_id: &str,
    date_range: &DateRange,
    validation_error: &str,
) -> String {
    let destination = archive_destination(
        sandbox_root.to_path_buf(),
        Some(portfolio.to_owned()),
        query_type,
        query_id,
        date_range,
    );
    let destination = non_overwriting_path(destination);
    let result = fs::create_dir_all(destination.parent().expect("sandbox file has parent"))
        .and_then(|_| fs::write(&destination, csv));
    match result {
        Ok(()) => format!(
            "{validation_error} Rejected CSV saved in sandbox: {}",
            destination.display()
        ),
        Err(error) => {
            format!("{validation_error} Rejected CSV could not be saved in sandbox: {error}")
        }
    }
}

fn save_rejected_csv_in_workspace(
    archive_destination: &Path,
    csv: &str,
    validation_error: &str,
) -> String {
    let Some(year_directory) = archive_destination.parent() else {
        return format!(
            "{validation_error} Rejected CSV could not be saved in sandbox: invalid archive destination"
        );
    };
    let Some(query_directory) = year_directory.parent() else {
        return format!(
            "{validation_error} Rejected CSV could not be saved in sandbox: invalid archive destination"
        );
    };
    let Some(filename) = archive_destination.file_name() else {
        return format!(
            "{validation_error} Rejected CSV could not be saved in sandbox: invalid archive filename"
        );
    };
    let destination = query_directory
        .join("sandbox")
        .join(year_directory.file_name().unwrap_or_default())
        .join(filename);
    let destination = non_overwriting_path(destination);
    match fs::create_dir_all(destination.parent().expect("sandbox file has parent"))
        .and_then(|_| fs::write(&destination, csv))
    {
        Ok(()) => format!(
            "{validation_error} Rejected CSV saved in sandbox: {}",
            destination.display()
        ),
        Err(error) => {
            format!("{validation_error} Rejected CSV could not be saved in sandbox: {error}")
        }
    }
}

fn non_overwriting_path(destination: PathBuf) -> PathBuf {
    if !destination.exists() {
        return destination;
    }
    let parent = destination.parent().expect("file has parent");
    let stem = destination
        .file_stem()
        .and_then(|value| value.to_str())
        .expect("sandbox filename is UTF-8");
    let extension = destination
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    for attempt in 2usize.. {
        let name = if extension.is_empty() {
            format!("{stem}.rejected-{attempt}")
        } else {
            format!("{stem}.rejected-{attempt}.{extension}")
        };
        let candidate = parent.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!("an unused sandbox filename is always found")
}

fn format_query_type(value: &str) -> String {
    let mut characters = value.chars();
    match characters.next() {
        Some(first) => first.to_uppercase().collect::<String>() + characters.as_str(),
        None => String::new(),
    }
}

fn flex_token<C: CredentialStore>(
    credentials: &C,
    configuration: &ibkr_flex_core::CollectionConfiguration,
) -> Result<String> {
    let token_reference = collection_store::token_reference(&configuration.uuid)?;
    credentials
        .get(&token_reference)
        .map_err(|_| format!("Missing Flex token for {}.", configuration.account))
        .map(keronext_credentials_core::SecretValue::expose)
}

fn workspace_flex_token<C: CredentialStore>(
    credentials: &C,
    configuration: &ibkr_flex_core::WorkspacePortfolioConfiguration,
) -> Result<String> {
    let reference =
        workspace_store::token_reference(&configuration.workspace, &configuration.portfolio)?;
    credentials
        .get(&reference)
        .map_err(|_| {
            format!(
                "Missing Flex token for {}/{}.",
                configuration.workspace, configuration.portfolio
            )
        })
        .map(keronext_credentials_core::SecretValue::expose)
}

fn validate(args: &[String]) -> Result<()> {
    let query_type = option(args, "--type").ok_or("--type is required.")?;
    let positional = positional_args(args, VALIDATE_OPTIONS)?;
    let file = match positional.as_slice() {
        [file] => *file,
        [] => return Err("A CSV file is required.".to_owned()),
        _ => return Err("Only one CSV file may be provided.".to_owned()),
    };
    let schema_dir = option(args, "--schema-dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("schemas/flex"));
    let mode = option(args, "--schema-mode")
        .map(SchemaMode::parse)
        .transpose()?
        .unwrap_or_default();
    let result = validate_csv_with_mode(Path::new(file), &schema_dir, query_type, mode)?;

    if !result.strict_columns {
        println!("WARNING: schema has no strict columns; only the section is validated.");
    }
    if !result.unknown_columns.is_empty() {
        eprintln!(
            "WARNING: unknown columns accepted in compatible mode: {}.",
            result.unknown_columns.join(", ")
        );
    }
    if result.data_rows == 0 {
        eprintln!("WARNING: report contains no data rows.");
    }
    println!(
        "Validation succeeded: {file} (detected schema v{}, latest v{})",
        result.schema_version, result.recommended_schema_version
    );
    if result.schema_version != result.recommended_schema_version {
        eprintln!(
            "WARNING: this report uses schema v{}; v{} is the latest available version. Consider recreating the IBKR Flex Query for future downloads.",
            result.schema_version, result.recommended_schema_version
        );
    }
    Ok(())
}

fn inventory(args: &[String]) -> Result<()> {
    if !positional_args(args, INVENTORY_OPTIONS)?.is_empty() {
        return Err("Usage: ibkr-flex-cli inventory --vault-file FILE --passphrase-env VARIABLE [--schema-dir DIRECTORY]".to_owned());
    }
    let vault = config_vault(args)?;
    let passphrase = vault_passphrase(args)?;
    let schema_dir = option(args, "--schema-dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("schemas/flex"));
    let configurations = collection_store::load_metadata(&vault, &passphrase)?;
    let (strategy, rules) = workspace_store::load_rules(&vault, &passphrase)?;
    let mut result = Inventory::default();
    for configuration in configurations {
        for rule in
            ibkr_flex_core::resolve_workspaces(&rules, &configuration.source_filename, strategy)?
        {
            let root = workspace_store::resolve_path(&rule.path)?;
            for query_type in configuration.query_ids.keys() {
                scan_query_directory(
                    &mut result,
                    &rule.workspace,
                    &configuration.account,
                    query_type,
                    &root
                        .join(&configuration.account)
                        .join("flex")
                        .join(query_type),
                    &schema_dir,
                );
            }
        }
    }
    let duplicate_warnings = result.duplicate_warnings();
    println!(
        "Monthly inventory: {} available unit(s), {} issue(s), {} duplicate warning(s).",
        result.available.len(),
        result.issues.len(),
        duplicate_warnings.len()
    );
    for key in result.available {
        println!(
            "AVAILABLE {} / {} / {} / {}",
            key.workspace, key.portfolio, key.query_type, key.month
        );
    }
    for issue in &result.issues {
        eprintln!("ISSUE {issue}");
    }
    for warning in duplicate_warnings {
        eprintln!("WARNING {warning}");
    }
    if result.issues.is_empty() {
        Ok(())
    } else {
        Err("Inventory completed with validation issues.".to_owned())
    }
}

fn workspace_inventory(
    configurations: &[ibkr_flex_core::CollectionConfiguration],
    strategy: ibkr_flex_core::WorkspaceResolutionStrategy,
    rules: &[ibkr_flex_core::WorkspaceRule],
) -> Result<Inventory> {
    let mut result = Inventory::default();
    let schema_dir = PathBuf::from("schemas/flex");
    for configuration in configurations {
        for rule in
            ibkr_flex_core::resolve_workspaces(rules, &configuration.source_filename, strategy)?
        {
            let root = workspace_store::resolve_path(&rule.path)?;
            for query_type in configuration.query_ids.keys() {
                scan_query_directory(
                    &mut result,
                    &rule.workspace,
                    &configuration.account,
                    query_type,
                    &root
                        .join(&configuration.account)
                        .join("flex")
                        .join(query_type),
                    &schema_dir,
                );
            }
        }
    }
    Ok(result)
}

fn option<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter()
        .position(|value| value == name)
        .and_then(|index| args.get(index + 1))
        .map(String::as_str)
}

fn positional_args<'a>(args: &'a [String], allowed_options: &[&str]) -> Result<Vec<&'a str>> {
    let mut positional = Vec::new();
    let mut seen_options = std::collections::HashSet::new();
    let mut index = 0;
    while index < args.len() {
        let argument = &args[index];
        if argument.starts_with("--") {
            if !allowed_options.contains(&argument.as_str()) {
                return Err(format!("Unknown option: {argument}."));
            }
            if !seen_options.insert(argument.as_str()) {
                return Err(format!("Option provided more than once: {argument}."));
            }
            if argument == "--include-flex-tokens" {
                index += 1;
                continue;
            }
            let value = args
                .get(index + 1)
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| format!("A value is required for {argument}."))?;
            let _ = value;
            index += 2;
        } else {
            positional.push(argument.as_str());
            index += 1;
        }
    }
    Ok(positional)
}

fn date_range(args: &[String]) -> Result<DateRange> {
    let max_days = option(args, "--max-days")
        .map(parse_max_days)
        .transpose()?
        .unwrap_or(IBKR_MAX_DAYS);
    let date = option(args, "--date");
    let date_start = option(args, "--from");
    let date_end = option(args, "--to");
    let range = match (date, date_start, date_end) {
        (Some(_), Some(_), _) | (Some(_), _, Some(_)) => {
            return Err("--date cannot be combined with --from or --to.".to_owned());
        }
        (Some(date), None, None) => parse_date_spec(date)?,
        (None, Some(date_start), Some(date_end)) => {
            date_range_from_bounds(date_start, date_end, max_days)?
        }
        (None, None, None) => last_complete_month(),
        _ => return Err("--from and --to must be provided together.".to_owned()),
    };
    if range.start.year() != range.end.year() || range.start.month() != range.end.month() {
        return Err("Downloads must cover exactly one calendar month.".to_owned());
    }
    Ok(range)
}

fn date_range_from_bounds(start: &str, end: &str, max_days: i64) -> Result<DateRange> {
    let start = parse_day(start, "--from")?;
    let end = parse_day(end, "--to")?;
    if end < start {
        return Err("The end date must be on or after the start date.".to_owned());
    }
    let days = i64::from(start.until(end).expect("valid date range").get_days());
    let days = days + 1;
    if days > max_days {
        return Err(format!(
            "The requested period covers {days} days, beyond the {max_days}-day limit."
        ));
    }
    let filename = if start == end {
        format!("{start}.csv")
    } else {
        format!("{}_to_{}.csv", start, end)
    };
    Ok(DateRange {
        start,
        end,
        filename,
    })
}

fn parse_date_spec(value: &str) -> Result<DateRange> {
    match value.len() {
        4 => {
            let year = value
                .parse::<i32>()
                .map_err(|_| "--date must be YYYY, YYYY-MM, or YYYY-MM-DD.".to_owned())?;
            let start = format!("{year}-01-01")
                .parse::<Date>()
                .map_err(|_| "--date must be YYYY, YYYY-MM, or YYYY-MM-DD.")?;
            Ok(DateRange {
                start,
                end: start.last_of_year(),
                filename: format!("{value}.csv"),
            })
        }
        7 => {
            let start = format!("{value}-01")
                .parse::<Date>()
                .map_err(|_| "--date must be YYYY, YYYY-MM, or YYYY-MM-DD.".to_owned())?;
            Ok(DateRange {
                end: last_day(start),
                start,
                filename: format!("{value}.csv"),
            })
        }
        10 => {
            let date = parse_day(value, "--date")?;
            Ok(DateRange {
                start: date,
                end: date,
                filename: format!("{value}.csv"),
            })
        }
        _ => Err("--date must be YYYY, YYYY-MM, or YYYY-MM-DD.".to_owned()),
    }
}

fn parse_max_days(value: &str) -> Result<i64> {
    let days = value
        .parse::<i64>()
        .map_err(|_| "--max-days must be an integer between 1 and 365.".to_owned())?;
    if !(1..=IBKR_MAX_DAYS).contains(&days) {
        return Err("--max-days must be an integer between 1 and 365.".to_owned());
    }
    Ok(days)
}

fn parse_day(value: &str, option_name: &str) -> Result<Date> {
    value
        .parse::<Date>()
        .map_err(|_| format!("{option_name} must be YYYY-MM-DD."))
}

fn parse_min_date(value: &str, context: &str) -> Result<Date> {
    if value.len() != 8 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!("{context}: min_date must be YYYYMMDD."));
    }
    let date = format!("{}-{}-{}", &value[..4], &value[4..6], &value[6..8]);
    date.parse::<Date>()
        .map_err(|_| format!("{context}: min_date must be a valid YYYYMMDD date."))
}

/// Returns at most the last twelve closed months. A configured minimum date
/// excludes a month only when that month's last calendar day is earlier.
fn monthly_download_periods(min_date: Option<Date>) -> Vec<DateRange> {
    let today = Timestamp::now().to_zoned_datetime(TimeZone::UTC).date();
    monthly_download_periods_for(today, min_date)
}

fn monthly_download_periods_for(today: Date, min_date: Option<Date>) -> Vec<DateRange> {
    let mut period = last_complete_month_for(today);
    let mut periods = Vec::with_capacity(12);
    for _ in 0..12 {
        if min_date.is_some_and(|minimum| period.end < minimum) {
            break;
        }
        periods.push(period.clone());
        let previous = period
            .start
            .yesterday()
            .expect("month has predecessor")
            .first_of_month();
        period = DateRange {
            start: previous,
            end: previous.last_of_month(),
            filename: String::new(),
        };
    }
    periods
}

/// A missing statement means that this monthly period and older ones must not
/// be requested again. The next month's first day is the inclusive bound.
fn min_date_after_unavailable_statement(period: &DateRange) -> String {
    let next = period.end.tomorrow().expect("month end has a successor");
    format!("{:04}{:02}{:02}", next.year(), next.month(), next.day())
}

fn last_complete_month() -> DateRange {
    let today = Timestamp::now().to_zoned_datetime(TimeZone::UTC).date();
    last_complete_month_for(today)
}

fn last_complete_month_for(today: Date) -> DateRange {
    let start = today
        .first_of_month()
        .yesterday()
        .expect("date before maximum")
        .first_of_month();
    DateRange {
        end: last_day(start),
        filename: format!("{:04}-{:02}.csv", start.year(), start.month()),
        start,
    }
}

fn last_day(month: Date) -> Date {
    month.last_of_month()
}

#[cfg(test)]
mod tests {
    use super::*;
    use keronext_credentials_core::{CredentialReference, InMemoryCredentialStore, SecretValue};
    use std::collections::BTreeMap;

    #[test]
    fn parses_month_and_day_date_specs() {
        let month = parse_date_spec("2026-08").expect("valid month");
        assert_eq!(month.start, "2026-08-01".parse::<Date>().unwrap());
        assert_eq!(month.end, "2026-08-31".parse::<Date>().unwrap());

        let day = parse_date_spec("2025-08-03").expect("valid day");
        assert_eq!(day.start, "2025-08-03".parse::<Date>().unwrap());
        assert_eq!(day.end, "2025-08-03".parse::<Date>().unwrap());
    }

    #[test]
    fn finds_the_last_complete_month_across_a_year_boundary() {
        assert_eq!(
            last_complete_month_for("2026-01-15".parse::<Date>().unwrap()),
            DateRange {
                start: "2025-12-01".parse::<Date>().unwrap(),
                end: "2025-12-31".parse::<Date>().unwrap(),
                filename: "2025-12.csv".to_owned(),
            }
        );
    }

    #[test]
    fn minimum_date_limits_months_without_excluding_its_own_month() {
        let minimum = parse_min_date("20260115", "test").unwrap();
        let periods =
            monthly_download_periods_for("2027-01-15".parse::<Date>().unwrap(), Some(minimum));
        assert_eq!(periods.len(), 12);
        assert_eq!(periods.last().unwrap().start, "2026-01-01".parse().unwrap());

        let minimum = parse_min_date("20260201", "test").unwrap();
        let periods =
            monthly_download_periods_for("2027-01-15".parse::<Date>().unwrap(), Some(minimum));
        assert_eq!(periods.len(), 11);
        assert_eq!(periods.last().unwrap().start, "2026-02-01".parse().unwrap());
    }

    #[test]
    fn rejects_an_invalid_configured_minimum_date() {
        assert!(parse_min_date("20260230", "test").is_err());
        assert!(parse_min_date("2026-02-01", "test").is_err());
    }

    #[test]
    fn unavailable_statement_advances_the_minimum_to_the_next_month() {
        let period = DateRange {
            start: "2026-10-01".parse().unwrap(),
            end: "2026-10-31".parse().unwrap(),
            filename: String::new(),
        };
        assert_eq!(min_date_after_unavailable_statement(&period), "20261101");
    }

    #[test]
    fn rejects_a_range_over_the_configured_limit() {
        let args = vec![
            "--from".to_owned(),
            "2025-01-01".to_owned(),
            "--to".to_owned(),
            "2025-01-02".to_owned(),
            "--max-days".to_owned(),
            "1".to_owned(),
        ];
        assert!(date_range(&args).is_err());
    }

    #[test]
    fn rejects_a_download_period_spanning_two_months() {
        let args = vec![
            "--from".to_owned(),
            "2026-08-31".to_owned(),
            "--to".to_owned(),
            "2026-09-01".to_owned(),
        ];
        assert_eq!(
            date_range(&args).unwrap_err(),
            "Downloads must cover exactly one calendar month."
        );
    }

    #[test]
    fn accepts_the_inclusive_ibkr_limit_in_a_leap_year() {
        let range = date_range_from_bounds("2024-01-01", "2024-12-30", IBKR_MAX_DAYS).unwrap();
        assert_eq!(range.start.to_string(), "2024-01-01");
        assert_eq!(range.end.to_string(), "2024-12-30");
        assert!(date_range_from_bounds("2024-01-01", "2024-12-31", IBKR_MAX_DAYS).is_err());
    }

    #[test]
    fn accepts_a_custom_single_month_period() {
        assert_eq!(
            date_range_from_bounds("2026-08-03", "2026-08-10", IBKR_MAX_DAYS).unwrap(),
            DateRange {
                start: "2026-08-03".parse::<Date>().unwrap(),
                end: "2026-08-10".parse::<Date>().unwrap(),
                filename: "2026-08-03_to_2026-08-10.csv".to_owned(),
            }
        );
    }

    #[test]
    fn summary_counts_downloads_existing_reports_and_failures() {
        let mut summary = DownloadSummary::default();
        summary.record("cash", Ok(true));
        summary.record("trades", Ok(false));
        summary.record("pnl", Ok(false));
        summary.record("nav_base", Err("IBKR temporarily unavailable".to_owned()));
        assert_eq!(
            summary.downloaded + summary.already_present + summary.failed.len(),
            4
        );
        assert_eq!(summary.failed, ["nav_base: IBKR temporarily unavailable"]);
    }

    #[test]
    fn interactive_menu_rejects_a_custom_archive_root() {
        let args = vec!["--root".to_owned(), "/archives/ibkr".to_owned()];
        assert!(positional_args(&args, INTERACTIVE_OPTIONS).is_err());
    }

    #[test]
    fn interactive_menu_makes_yaml_the_primary_exchange_format() {
        assert_eq!(
            INTERACTIVE_MENU_ITEMS[1..3],
            [
                "Import YAML configuration into Store",
                "Export YAML configuration from Store",
            ]
        );
    }

    #[test]
    fn yaml_projection_uses_workspace_and_portfolio_aliases_as_store_addresses() {
        let root =
            std::env::temp_dir().join(format!("ibkr-flex-yaml-projection-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let yaml = format!(
            "schema_version: 1\nworkspaces:\n  personal:\n    path: {}\n    portfolios:\n      - alias: cto\n        portfolio_type: live\n        flex_queries:\n          cash: 42\n        flex_token: test-secret\n",
            root.display()
        );
        let configuration = ibkr_flex_core::parse_yaml_configuration(&yaml).unwrap();

        let (configurations, rules) = yaml_download_projection(&configuration).unwrap();

        assert_eq!(configurations[0].uuid, "personal:cto");
        assert_eq!(configurations[0].source_filename, "personal--cto.yaml");
        assert_eq!(configurations[0].flex_token.as_deref(), Some("test-secret"));
        assert_eq!(rules[0].path, root.display().to_string());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn recognizes_the_ibkr_no_statement_response() {
        assert!(is_statement_unavailable(
            "IBKR SendRequest : Statement is not available."
        ));
        assert!(!is_statement_unavailable(
            "IBKR SendRequest : Server is unavailable."
        ));
        assert!(!is_statement_unavailable("Statement is not available."));
    }

    #[test]
    fn completing_tokens_without_configurations_does_not_rewrite_the_vault() {
        let path = std::env::temp_dir().join(format!(
            "ibkr-flex-empty-store-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap_or("test")
        ));
        let _ = std::fs::remove_file(&path);
        let vault = EncryptedVault::with_kdf(
            &path,
            keronext_vault_core::KdfParameters {
                memory_kib: 8,
                iterations: 1,
                parallelism: 1,
            },
        )
        .unwrap();
        collection_store::apply(&vault, "passphrase", &[], SynchronizationStrategy::Merge).unwrap();
        let before = std::fs::read(&path).unwrap();

        assert_eq!(
            complete_missing_tokens(&vault, "passphrase"),
            Err(
                "No configuration in the store. Import the configuration CSV before completing Flex tokens."
                    .to_owned()
            )
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn replaces_only_an_existing_flex_token() {
        let uuid = "550e8400-e29b-41d4-a716-446655440000";
        let mut configurations = vec![ibkr_flex_core::CollectionConfiguration {
            uuid: uuid.to_owned(),
            source_filename: "perso-ptf.csv".to_owned(),
            account: "perso-ptf".to_owned(),
            account_type: "live".to_owned(),
            query_min_dates: BTreeMap::new(),
            flex_token: Some("old-token".to_owned()),
            query_ids: BTreeMap::from([("cash".to_owned(), Some(42))]),
        }];

        replace_flex_token(&mut configurations, uuid, "new-token".to_owned()).unwrap();

        assert_eq!(configurations[0].flex_token.as_deref(), Some("new-token"));
        assert!(
            replace_flex_token(
                &mut configurations,
                "650e8400-e29b-41d4-a716-446655440000",
                "other-token".to_owned()
            )
            .is_err()
        );
        configurations[0].flex_token = None;
        assert!(replace_flex_token(&mut configurations, uuid, "other-token".to_owned()).is_err());
    }

    #[test]
    fn configuration_fetches_are_archived_by_portfolio_and_query_type() {
        let root = PathBuf::from("data");
        let date_range = DateRange {
            start: "2026-11-01".parse::<Date>().unwrap(),
            end: "2026-11-30".parse::<Date>().unwrap(),
            filename: "2026-11.csv".to_owned(),
        };
        let destination = archive_destination(
            root,
            Some("perso".to_owned()),
            "cash",
            "1190417",
            &date_range,
        );
        assert_eq!(
            destination,
            PathBuf::from("data/perso/flex/cash/2026/flex.1190417.Cash.20261101.20261130.csv")
        );
    }

    #[test]
    fn synchronizing_directory_removes_a_deleted_source_from_the_store() {
        let directory = std::env::temp_dir().join(format!(
            "ibkr-flex-sync-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).unwrap();
        let vault_path = directory.join("vault.secrets");
        let vault = EncryptedVault::with_kdf(
            &vault_path,
            keronext_vault_core::KdfParameters {
                memory_kib: 8,
                iterations: 1,
                parallelism: 1,
            },
        )
        .unwrap();
        vault.initialize("passphrase").unwrap();
        let options = || {
            vec![
                "--vault-file".to_owned(),
                vault_path.display().to_string(),
                "--passphrase-env".to_owned(),
                "TEST_SYNC_PASSPHRASE".to_owned(),
                "--confirm".to_owned(),
                "APPLY".to_owned(),
            ]
        };
        unsafe { std::env::set_var("TEST_SYNC_PASSPHRASE", "passphrase") };
        fs::write(
            directory.join("a.csv"),
            "portfolio;portfolio_type;flex_query;flex_query_id;min_date\na;live;cash;1;20260115\n",
        )
        .unwrap();
        config_sync_directory(directory.to_str().unwrap(), &options()).unwrap();
        assert_eq!(
            collection_store::load(&vault, "passphrase").unwrap()[0]
                .query_min_dates
                .get("cash")
                .map(String::as_str),
            Some("20260115")
        );
        fs::remove_file(directory.join("a.csv")).unwrap();
        fs::write(
            directory.join("b.csv"),
            "portfolio;portfolio_type;flex_query;flex_query_id\nb;live;cash;2\n",
        )
        .unwrap();
        config_sync_directory(directory.to_str().unwrap(), &options()).unwrap();
        let configurations = collection_store::load(&vault, "passphrase").unwrap();
        assert_eq!(configurations.len(), 1);
        assert_eq!(configurations[0].source_filename, "b.csv");
        unsafe { std::env::remove_var("TEST_SYNC_PASSPHRASE") };
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn resolves_a_collection_token_through_an_injected_credential_store() {
        let configuration = ibkr_flex_core::CollectionConfiguration {
            uuid: "550e8400-e29b-41d4-a716-446655440000".to_owned(),
            source_filename: "demo.csv".to_owned(),
            account: "Demo".to_owned(),
            account_type: "live".to_owned(),
            query_min_dates: BTreeMap::new(),
            flex_token: None,
            query_ids: BTreeMap::from([("cash".to_owned(), Some(42))]),
        };
        let reference =
            CredentialReference::parse(format!("vault:ibkr-flex-token:{}", configuration.uuid))
                .unwrap();
        let mut credentials = InMemoryCredentialStore::default();
        credentials.put(reference, SecretValue::new("token"));

        assert_eq!(flex_token(&credentials, &configuration).unwrap(), "token");
    }

    #[test]
    fn preserves_rejected_csvs_without_overwriting_an_earlier_file() {
        let directory = std::env::temp_dir().join(format!(
            "ibkr-flex-sandbox-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let range = DateRange {
            start: "2026-08-01".parse().unwrap(),
            end: "2026-08-31".parse().unwrap(),
            filename: String::new(),
        };
        let first = save_rejected_csv_to(
            &directory,
            "invalid-one",
            "perso",
            "cash",
            "42",
            &range,
            "invalid report",
        );
        let second = save_rejected_csv_to(
            &directory,
            "invalid-two",
            "perso",
            "cash",
            "42",
            &range,
            "invalid report",
        );
        assert!(first.contains("sandbox:"), "{first}");
        assert!(second.contains("rejected-2.csv"), "{second}");
        let files = std::fs::read_dir(directory.join("perso/flex/cash/2026"))
            .unwrap()
            .count();
        assert_eq!(files, 2);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
