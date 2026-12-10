use crate::{
    Result, collection_store, config::DEFAULT_ARCHIVE_ROOT, fetch::download_report,
    validate::validate_csv, workspace_store,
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
    collections::BTreeMap,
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
const VALIDATE_OPTIONS: &[&str] = &["--type", "--schema-dir"];
const INTERACTIVE_OPTIONS: &[&str] = &["--vault-file", "--root"];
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
const DEFAULT_VAULT_FILE: &str = "ibkr-flex.secrets";

const USAGE: &str = "Usage: ibkr-flex-cli [interactive | fetch | validate | list | config]";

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
        [command, file, options @ ..] if command == "import" => config_import(file, options),
        [command, directory, options @ ..] if command == "import-directory" => {
            config_sync_directory(directory, options)
        }
        [command, directory, options @ ..] if command == "sync-directory" => {
            config_sync_directory(directory, options)
        }
        [command, options @ ..] if command == "build" => config_build(options),
        [command, file, options @ ..] if command == "export" => config_export(file, options),
        [command, options @ ..] if command == "complete-tokens" => config_complete_tokens(options),
        [command, action, name, path, options @ ..]
            if command == "workspace" && action == "add" => config_workspace_add(name, path, options),
        [command, action, file, options @ ..]
            if command == "workspace" && action == "import" => config_workspace_import(file, options),
        [command, action, strategy, options @ ..]
            if command == "workspace" && action == "strategy" => {
            config_workspace_strategy(strategy, options)
        }
        _ => Err("Usage: ibkr-flex-cli config build --input DIRECTORY --output DIRECTORY | config import CONFIG.csv --vault-file FILE --passphrase-env VARIABLE [--strategy merge|replace --confirm APPLY] | config export CONFIG.csv --vault-file FILE --passphrase-env VARIABLE | config complete-tokens --vault-file FILE --passphrase-env VARIABLE".to_owned()),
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
        if rule.uuid.as_ref().is_some_and(|uuid| {
            !configurations
                .iter()
                .any(|configuration| &configuration.uuid == uuid)
        }) {
            return Err(format!(
                "Unknown configuration UUID in workspace CSV: {}.",
                rule.uuid.as_deref().unwrap_or_default()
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
            if rule.uuid.as_ref().is_some_and(|uuid| {
                !imported
                    .iter()
                    .any(|configuration| &configuration.uuid == uuid)
            }) {
                return Err(format!(
                    "Unknown configuration UUID in {}: {}.",
                    path.display(),
                    rule.uuid.as_deref().unwrap_or_default()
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
    for required in ["account", "account_type", "flex_query", "api_key"] {
        if column(required).is_none() {
            return Err(format!("{}: missing {required} column.", path.display()));
        }
    }
    let mut account = None;
    let mut account_type = None;
    let mut query_ids = BTreeMap::new();
    let mut uuid = None;
    let mut token = None;
    for (row_index, row) in reader.records().enumerate() {
        let row =
            row.map_err(|error| format!("{} row {}: {error}", path.display(), row_index + 2))?;
        let value = |name: &str| {
            row.get(column(name).expect("required column"))
                .unwrap_or("")
                .trim()
        };
        let account_value = value("account");
        let type_value = value("account_type");
        let query = value("flex_query");
        let id = value("api_key").parse::<u64>().map_err(|_| {
            format!(
                "{} row {}: api_key must be a positive Flex Query ID.",
                path.display(),
                row_index + 2
            )
        })?;
        if account_value.is_empty()
            || !matches!(type_value, "live" | "paper")
            || !ibkr_flex_core::FLEX_QUERY_TYPES.contains(&query)
            || id == 0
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
        for required in ["account", "account_type", "flex_query", "api_key"] {
            if !headers.iter().any(|value| value == required) {
                return Err(format!("{}: missing {required} column.", path.display()));
            }
        }
        let column = |name: &str| headers.iter().position(|value| value == name);
        let index = |name: &str| column(name).expect("required column");
        let mut account = None;
        let mut account_type = None;
        let mut query_ids = BTreeMap::new();
        let mut supplied_uuid = None;
        let mut token = None;
        for (row_index, row) in reader.records().enumerate() {
            let row =
                row.map_err(|error| format!("{} row {}: {error}", path.display(), row_index + 2))?;
            let account_value = row.get(index("account")).unwrap_or("").trim();
            let type_value = row.get(index("account_type")).unwrap_or("").trim();
            let query = row.get(index("flex_query")).unwrap_or("").trim();
            let id = row
                .get(index("api_key"))
                .unwrap_or("")
                .trim()
                .parse::<u64>()
                .map_err(|_| {
                    format!(
                        "{} row {}: api_key must be a positive Flex Query ID.",
                        path.display(),
                        row_index + 2
                    )
                })?;
            if account_value.is_empty()
                || !matches!(type_value, "live" | "paper")
                || !ibkr_flex_core::FLEX_QUERY_TYPES.contains(&query)
                || id == 0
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
        }
        let configuration = known.get(&filename).cloned().unwrap_or_else(|| {
            ibkr_flex_core::CollectionConfiguration {
                uuid: supplied_uuid.unwrap_or_else(new_uuid),
                source_filename: filename.clone(),
                account: account.unwrap_or_default(),
                account_type: account_type.unwrap_or_default(),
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
    let archive_root = option(args, "--root")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_ARCHIVE_ROOT));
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
    if collection_store::load_metadata(&vault, &passphrase)?.is_empty() {
        println!("No configuration in the store; synchronize configuration CSV files first.");
        interactive_import_directory(&vault, &passphrase)?;
        if collection_store::load_metadata(&vault, &passphrase)?.is_empty() {
            return Err("No configuration was imported.".to_owned());
        }
    }
    loop {
        println!("\nIBKR Flex — menu");
        let action = choose(
            "Choice",
            &[
                "Download reports for the last complete calendar month".to_owned(),
                "Synchronize configuration CSV files with Store".to_owned(),
                "Export configurations to CSV files".to_owned(),
                "Complete missing Flex tokens".to_owned(),
                "View portfolios, Flex Queries and workspaces".to_owned(),
                "Exit".to_owned(),
            ],
        )?;
        match action {
            0 => {
                let credentials = vault
                    .unlock(&passphrase)
                    .map_err(|_| "Incorrect password or unreadable vault.".to_owned())?;
                let configurations = collection_store::load_metadata(&vault, &passphrase)?;
                download_collection_reports(&credentials, &configurations, &archive_root).await?
            }
            1 => interactive_import_directory(&vault, &passphrase)?,
            2 => interactive_export(&vault, &passphrase)?,
            3 => complete_missing_tokens(&vault, &passphrase)?,
            4 => {
                let configurations = collection_store::load(&vault, &passphrase)?;
                let (strategy, rules) = workspace_store::load_rules(&vault, &passphrase)?;
                print_configurations(&configurations)?;
                print_workspace_resolution(&configurations, strategy, &rules)?;
            }
            5 => return Ok(()),
            _ => unreachable!("choice is validated"),
        }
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

async fn download_collection_reports<C: CredentialStore>(
    credentials: &C,
    configurations: &[ibkr_flex_core::CollectionConfiguration],
    archive_root: &Path,
) -> Result<()> {
    if configurations.is_empty() {
        return Err("No configuration in the store.".to_owned());
    }
    let configuration_index = choose(
        "Portfolio",
        &configurations
            .iter()
            .map(|configuration| format!("{} ({})", configuration.account, configuration.uuid))
            .collect::<Vec<_>>(),
    )?;
    let configuration = &configurations[configuration_index];
    let selection = choose(
        "Reports",
        &["All configured reports".to_owned(), "One report".to_owned()],
    )?;
    let query_types: Vec<_> = if selection == 0 {
        configuration
            .query_ids
            .iter()
            .map(|(kind, query_id)| (kind.clone(), *query_id))
            .collect()
    } else {
        let choices: Vec<_> = configuration.query_ids.keys().cloned().collect();
        let index = choose("Flex Query", &choices)?;
        let kind = &choices[index];
        vec![(kind.clone(), configuration.query_ids[kind])]
    };
    let period = choose_period()?;
    let token = flex_token(credentials, configuration)?;
    let total = query_types.len();
    let mut summary = DownloadSummary::default();
    for (index, (query_type, query_id)) in query_types.into_iter().enumerate() {
        let result = download_and_archive(
            &query_type,
            query_id.to_string(),
            token.clone(),
            archive_root.to_owned(),
            Some(configuration.uuid.clone()),
            &period,
        )
        .await;
        summary.record(&query_type, result);
        if index + 1 < total {
            println!("Waiting 2 seconds to comply with the IBKR rate limit…");
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
    summary.print();
    if summary.failed.is_empty() {
        Ok(())
    } else {
        Err("One or more reports could not be downloaded.".to_owned())
    }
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

fn choose_period() -> Result<DateRange> {
    let selected = choose(
        "Period",
        &[
            "Last complete calendar month".to_owned(),
            "One calendar month (YYYY-MM)".to_owned(),
            "A custom period (YYYY-MM-DD to YYYY-MM-DD)".to_owned(),
        ],
    )?;
    match selected {
        0 => Ok(last_complete_month()),
        1 => parse_date_spec(&prompt("Month")?),
        2 => date_range_from_bounds(&prompt("Start date")?, &prompt("End date")?, IBKR_MAX_DAYS),
        _ => unreachable!("choice is validated"),
    }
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
            "- {}: {} | {} | {}",
            rule.workspace,
            rule.path,
            rule.uuid.as_deref().unwrap_or("any UUID"),
            rule.regex.as_deref().unwrap_or("any portfolio")
        );
    }
    println!("Resolved destinations:");
    for configuration in configurations {
        let destinations = ibkr_flex_core::resolve_workspaces(
            rules,
            &configuration.uuid,
            &configuration.account,
            strategy,
        )?;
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
            println!("- {query_type}: {query_id}");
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
        ibkr_flex_core::resolve_workspaces(&rules, uuid, &configuration.account, strategy)?;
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
                archive_destination(root, Some(portfolio.to_owned()), query_type, date_range),
            )),
            Err(error) => Err(format!("{}: {error}", rule.workspace)),
        })
        .collect::<Result<Vec<_>>>()?;
    if pending.iter().all(|(_, destination)| destination.exists()) {
        return Ok(());
    }
    let csv = download_report(&token, &query_id, date_range.start, date_range.end).await?;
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
    let destination = archive_destination(root, configuration_path, query_type, date_range);
    if destination.exists() {
        println!(
            "Report already present; download skipped: {}",
            destination.display()
        );
        return Ok(false);
    }
    let csv = download_report(&token, &query_id, date_range.start, date_range.end).await?;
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
    date_range: &DateRange,
) -> PathBuf {
    if let Some(configuration_id) = configuration_path {
        root.push(configuration_id);
    }
    root.push(query_type);
    root.push(date_range.end.year().to_string());
    root.push(&date_range.filename);
    root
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
    let result = validate_csv(Path::new(file), &schema_dir, query_type)?;

    if !result.strict_columns {
        println!("WARNING: schema has no strict columns; only the section is validated.");
    }
    if result.data_rows == 0 {
        eprintln!("WARNING: report contains no data rows.");
    }
    println!(
        "Validation succeeded: {file} (schema v{})",
        result.schema_version
    );
    Ok(())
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
    fn accepts_the_inclusive_ibkr_limit_in_a_leap_year() {
        let range = date_range_from_bounds("2024-01-01", "2024-12-30", IBKR_MAX_DAYS).unwrap();
        assert_eq!(range.start.to_string(), "2024-01-01");
        assert_eq!(range.end.to_string(), "2024-12-30");
        assert!(date_range_from_bounds("2024-01-01", "2024-12-31", IBKR_MAX_DAYS).is_err());
    }

    #[test]
    fn accepts_a_custom_period_for_the_interactive_menu() {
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
    fn interactive_menu_accepts_a_custom_archive_root() {
        let args = vec!["--root".to_owned(), "/archives/ibkr".to_owned()];
        assert!(
            positional_args(&args, INTERACTIVE_OPTIONS)
                .unwrap()
                .is_empty()
        );
        assert_eq!(option(&args, "--root"), Some("/archives/ibkr"));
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
    fn configuration_fetches_are_archived_by_uuid_query_and_year() {
        let root = PathBuf::from("data");
        let date_range = DateRange {
            start: "2026-11-01".parse::<Date>().unwrap(),
            end: "2026-11-30".parse::<Date>().unwrap(),
            filename: "2026-11.csv".to_owned(),
        };
        let destination = archive_destination(root, Some("perso".to_owned()), "cash", &date_range);
        assert_eq!(
            destination,
            PathBuf::from("data/perso/cash/2026/2026-11.csv")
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
            "account;account_type;flex_query;api_key\na;live;cash;1\n",
        )
        .unwrap();
        config_sync_directory(directory.to_str().unwrap(), &options()).unwrap();
        fs::remove_file(directory.join("a.csv")).unwrap();
        fs::write(
            directory.join("b.csv"),
            "account;account_type;flex_query;api_key\nb;live;cash;2\n",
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
            flex_token: None,
            query_ids: BTreeMap::from([("cash".to_owned(), 42)]),
        };
        let reference =
            CredentialReference::parse(format!("vault:ibkr-flex-token:{}", configuration.uuid))
                .unwrap();
        let mut credentials = InMemoryCredentialStore::default();
        credentials.put(reference, SecretValue::new("token"));

        assert_eq!(flex_token(&credentials, &configuration).unwrap(), "token");
    }
}
