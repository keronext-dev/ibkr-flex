use crate::{
    Result, collection_store,
    fetch::download_report,
    inventory::{Inventory, MonthlyKey, scan_query_directory},
    validate::{SchemaMode, validate_csv_bytes, validate_csv_with_mode},
    workspace_store, yaml_store,
};
use ibkr_flex_core::{
    ScanResult, SynchronizationStrategy, parse_scan_configuration, scan_csv,
    validate_unique_flex_queries,
};
use jiff::{Timestamp, civil::Date, tz::TimeZone};
use keronext_credentials_core::CredentialStore;
use keronext_vault_core::EncryptedVault;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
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
const SCAN_OPTIONS: &[&str] = &["--config", "--flex-query"];
const INVENTORY_OPTIONS: &[&str] = &["--vault-file", "--passphrase-env", "--schema-dir"];
const INTERACTIVE_OPTIONS: &[&str] = &["--vault-file"];
const CONFIG_COMPLETE_TOKENS_OPTIONS: &[&str] = &["--vault-file", "--passphrase-env"];
const CONFIG_YAML_OPTIONS: &[&str] = &["--vault-file", "--passphrase-env"];
const CONFIG_YAML_EXPORT_OPTIONS: &[&str] =
    &["--vault-file", "--passphrase-env", "--include-flex-tokens"];
const DEFAULT_VAULT_FILE: &str = "ibkr-flex.kdbx";
const INTERACTIVE_MENU_ITEMS: &[&str] = &[
    "Download missing monthly reports",
    "Import YAML configuration into Store",
    "Export YAML configuration from Store",
    "Complete missing Flex tokens",
    "Replace an existing Flex token",
    "View portfolios, Flex Queries and workspaces",
    "Validate a CSV against a Flex Query schema",
    "Scan Flex CSV fields",
    "Exit",
];

const USAGE: &str =
    "Usage: ibkr-flex-cli [interactive | fetch | validate | scan | inventory | list | config]";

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
        Some("scan") => scan(&args[1..]),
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
    if let Some(message) = yaml_configuration_startup_message(yaml_store::load(&vault, &passphrase))
    {
        eprintln!("{message}");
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
            7 => interactive_scan(&vault, &passphrase)?,
            8 => return Ok(()),
            _ => unreachable!("choice is validated"),
        }
    }
}

fn yaml_configuration_startup_message(
    result: Result<ibkr_flex_core::YamlConfiguration>,
) -> Option<String> {
    match result {
        Ok(_) => None,
        Err(error) if error == "No YAML configuration is stored." => {
            Some("No YAML configuration is stored; import one from the menu.".to_owned())
        }
        Err(error) => Some(format!(
            "WARNING: stored YAML configuration is invalid ({error}); import a valid YAML configuration from the menu to replace it."
        )),
    }
}

fn interactive_yaml_import(vault: &EncryptedVault, passphrase: &str) -> Result<()> {
    let path = prompt("YAML configuration file (default conf/flex-queries/configuration-ib.yaml)")?;
    let file = if path.is_empty() {
        "conf/flex-queries/configuration-ib.yaml"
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
    let path = prompt("YAML output file (default conf/flex-queries/configuration-ib.yaml)")?;
    let file = if path.is_empty() {
        "conf/flex-queries/configuration-ib.yaml"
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

fn interactive_scan(vault: &EncryptedVault, passphrase: &str) -> Result<()> {
    let path = prompt("Scan configuration file (default conf/flex-queries/scan.yaml)")?;
    let file = if path.is_empty() {
        "conf/flex-queries/scan.yaml"
    } else {
        &path
    };
    let configuration = fs::read_to_string(file)
        .map_err(|error| format!("Could not read scan configuration {file}: {error}"))?;
    let configuration = parse_scan_configuration(&configuration)?;
    let configurations = collection_store::load_metadata(vault, passphrase)?;
    if configurations.is_empty() {
        return Err("No configuration in the store; import YAML configuration first.".to_owned());
    }
    let mut choices = vec!["All portfolios".to_owned()];
    choices.extend(
        configurations
            .iter()
            .map(|configuration| format!("{} ({})", configuration.account, configuration.uuid)),
    );
    let selected = choose("Portfolio", &choices)?;
    let selected = if selected == 0 {
        configurations
    } else {
        vec![configurations[selected - 1].clone()]
    };
    let mut query_choices = vec!["All Flex Queries".to_owned()];
    query_choices.extend(
        ibkr_flex_core::FLEX_QUERY_TYPES
            .iter()
            .map(|query| (*query).to_owned()),
    );
    let selected_query = choose_or_default("Flex Query type", &query_choices, 0)?;
    let query_types = if selected_query == 0 {
        selected
            .iter()
            .flat_map(|portfolio| portfolio.query_ids.iter())
            .filter_map(|(query_type, query_id)| query_id.map(|_| query_type.clone()))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
    } else {
        vec![query_choices[selected_query].clone()]
    };
    let (strategy, rules) = workspace_store::load_rules(vault, passphrase)?;
    let mut results = Vec::new();
    for query_type in query_types {
        let mut inventory = Inventory::default();
        for portfolio in &selected {
            for rule in
                ibkr_flex_core::resolve_workspaces(&rules, &portfolio.source_filename, strategy)?
            {
                let root = workspace_store::resolve_path(&rule.path)?;
                scan_query_directory(
                    &mut inventory,
                    &rule.workspace,
                    &portfolio.account,
                    &query_type,
                    &root.join(&portfolio.account).join("flex").join(&query_type),
                    Path::new("schemas/flex"),
                );
            }
        }
        for issue in &inventory.issues {
            eprintln!("WARNING: excluded from scan: {issue}");
        }
        let files = inventory.files_for_query(&query_type);
        if files.is_empty() {
            if selected_query == 0 {
                eprintln!("WARNING: no valid archived {query_type} CSV file was found.");
                continue;
            }
            return Err(format!(
                "No valid archived {query_type} CSV file was found."
            ));
        }
        results.push(scan_files(&configuration, &query_type, &files)?);
    }
    if results.is_empty() {
        return Err(
            "No valid archived CSV file was found for the selected Flex Queries.".to_owned(),
        );
    }
    print_scan_results(&results)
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
                Ok((
                    query_type.clone(),
                    monthly_download_periods(
                        first_available_month(&inventory, &configuration.account, query_type),
                        min_date,
                    ),
                ))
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
            for rule in &destinations {
                let missing_months = missing_months_for_workspace(
                    periods,
                    &inventory.available,
                    &rule.workspace,
                    &configuration.account,
                    query_type,
                );
                missing_report_destinations += missing_months.len();
                if !missing_months.is_empty() {
                    missing_by_query_and_workspace
                        .entry((query_type.clone(), rule.workspace.clone()))
                        .or_default()
                        .extend(missing_months);
                }
            }
            let available_reports = expected_reports.saturating_sub(missing_report_destinations);
            println!(
                "Inventory before download (eligible closed months): {available_reports} valid report/month file(s) found, {missing_report_destinations} missing."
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

fn choose_or_default(label: &str, values: &[String], default: usize) -> Result<usize> {
    for (index, value) in values.iter().enumerate() {
        println!("{}. {}", index + 1, value);
    }
    print!("{label} (default {}) : ", default + 1);
    io::stdout()
        .flush()
        .map_err(|_| "Terminal output is unavailable.")?;
    let mut input = String::new();
    io::stdin()
        .read_line(&mut input)
        .map_err(|_| "Terminal input is unavailable.")?;
    if input.trim().is_empty() {
        return Ok(default);
    }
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
    for (index, configuration) in configurations.iter().enumerate() {
        if index > 0 {
            println!();
        }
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

fn scan(args: &[String]) -> Result<()> {
    let config = option(args, "--config").ok_or("--config is required.")?;
    let flex_query = option(args, "--flex-query").ok_or("--flex-query is required.")?;
    let files = positional_args(args, SCAN_OPTIONS)?;
    if files.is_empty() {
        return Err("At least one CSV file is required.".to_owned());
    }
    let configuration = fs::read_to_string(config)
        .map_err(|error| format!("Could not read scan configuration {config}: {error}"))?;
    let configuration = parse_scan_configuration(&configuration)?;
    let result = scan_files(&configuration, flex_query, &files)?;
    print_scan_result(&result)
}

fn scan_files(
    configuration: &ibkr_flex_core::ScanConfiguration,
    flex_query: &str,
    files: &[impl AsRef<Path>],
) -> Result<ScanResult> {
    let mut result: Option<ScanResult> = None;
    for file in files {
        let file = file.as_ref();
        let csv = fs::File::open(file)
            .map_err(|error| format!("Could not open CSV file {}: {error}", file.display()))?;
        let scanned = scan_csv(configuration, flex_query, csv)?;
        match &mut result {
            Some(accumulated) => accumulated.merge(scanned)?,
            None => result = Some(scanned),
        }
    }
    result.ok_or_else(|| "At least one CSV file is required.".to_owned())
}

fn print_scan_result(result: &ScanResult) -> Result<()> {
    println!(
        "{}",
        serde_json::to_string_pretty(result)
            .map_err(|error| format!("Could not render scan result: {error}"))?
    );
    Ok(())
}

fn print_scan_results(results: &[ScanResult]) -> Result<()> {
    #[derive(serde::Serialize)]
    struct Summary<'a> {
        flex_queries: &'a [ScanResult],
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&Summary {
            flex_queries: results,
        })
        .map_err(|error| format!("Could not render scan result: {error}"))?
    );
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

/// Returns the earliest archived month for a portfolio and Flex Query type.
fn first_available_month(inventory: &Inventory, portfolio: &str, query_type: &str) -> Option<Date> {
    inventory
        .available
        .iter()
        .filter(|key| key.portfolio == portfolio && key.query_type == query_type)
        .filter_map(|key| format!("{}01", key.month).parse::<Date>().ok())
        .min()
}

fn monthly_download_periods(
    first_available: Option<Date>,
    min_date: Option<Date>,
) -> Vec<DateRange> {
    let today = Timestamp::now().to_zoned_datetime(TimeZone::UTC).date();
    monthly_download_periods_for(today, first_available, min_date)
}

fn monthly_download_periods_for(
    today: Date,
    first_available: Option<Date>,
    min_date: Option<Date>,
) -> Vec<DateRange> {
    let mut period = last_complete_month_for(today);
    let first_month = match (first_available, min_date) {
        (Some(first), Some(minimum)) => Some(first.max(minimum).first_of_month()),
        (first, minimum) => first.or(minimum).map(|date| date.first_of_month()),
    };
    let mut periods = Vec::new();
    loop {
        if first_month.is_none() && periods.len() == 12 {
            break;
        }
        if first_month.is_some_and(|first| period.start < first) {
            break;
        }
        periods.push(period.clone());
        if first_month.is_some_and(|first| period.start == first) {
            break;
        }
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

fn missing_months_for_workspace(
    periods: &[DateRange],
    available: &BTreeSet<MonthlyKey>,
    workspace: &str,
    portfolio: &str,
    query_type: &str,
) -> Vec<String> {
    periods
        .iter()
        .map(|period| format!("{:04}{:02}", period.start.year(), period.start.month()))
        .filter(|month| {
            !available.contains(&MonthlyKey {
                workspace: workspace.to_owned(),
                portfolio: portfolio.to_owned(),
                query_type: query_type.to_owned(),
                month: month.clone(),
            })
        })
        .collect()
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
    use std::{
        collections::BTreeMap,
        time::{SystemTime, UNIX_EPOCH},
    };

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
        let periods = monthly_download_periods_for(
            "2027-01-15".parse::<Date>().unwrap(),
            None,
            Some(minimum),
        );
        assert_eq!(periods.len(), 12);
        assert_eq!(periods.last().unwrap().start, "2026-01-01".parse().unwrap());

        let minimum = parse_min_date("20260201", "test").unwrap();
        let periods = monthly_download_periods_for(
            "2027-01-15".parse::<Date>().unwrap(),
            None,
            Some(minimum),
        );
        assert_eq!(periods.len(), 11);
        assert_eq!(periods.last().unwrap().start, "2026-02-01".parse().unwrap());
    }

    #[test]
    fn reports_november_when_december_inventory_has_reports_from_december_2024_to_october_2026() {
        let first_month = "2024-12-01".parse::<Date>().unwrap();
        let today = "2026-12-22".parse::<Date>().unwrap();
        let mut available = BTreeSet::new();
        let mut month = first_month;
        let missing_month = "2026-11-01".parse::<Date>().unwrap();
        while month < missing_month {
            available.insert(MonthlyKey {
                workspace: "test-workspace".to_owned(),
                portfolio: "test-portfolio".to_owned(),
                query_type: "cash".to_owned(),
                month: format!("{:04}{:02}", month.year(), month.month()),
            });
            month = month.last_of_month().tomorrow().unwrap().first_of_month();
        }
        let periods = monthly_download_periods_for(today, Some(first_month), None);

        assert_eq!(
            missing_months_for_workspace(
                &periods,
                &available,
                "test-workspace",
                "test-portfolio",
                "cash"
            ),
            vec!["202611"]
        );
    }

    #[test]
    fn uses_the_first_available_month_instead_of_a_twelve_month_window() {
        let periods = monthly_download_periods_for(
            "2026-12-22".parse::<Date>().unwrap(),
            Some("2024-12-01".parse::<Date>().unwrap()),
            None,
        );

        assert_eq!(periods.len(), 24);
        assert_eq!(
            periods.first().unwrap().start,
            "2026-11-01".parse().unwrap()
        );
        assert_eq!(periods.last().unwrap().start, "2024-12-01".parse().unwrap());
    }

    #[test]
    fn configured_minimum_prevents_downloading_older_missing_months() {
        let periods = monthly_download_periods_for(
            "2026-12-22".parse().unwrap(),
            Some("2024-12-01".parse().unwrap()),
            Some("2026-06-15".parse().unwrap()),
        );
        assert_eq!(periods.last().unwrap().start, "2026-06-01".parse().unwrap());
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
        assert_eq!(INTERACTIVE_MENU_ITEMS[7], "Scan Flex CSV fields");
    }

    #[test]
    fn invalid_stored_yaml_does_not_prevent_interactive_recovery() {
        assert_eq!(
            yaml_configuration_startup_message(Err(
                "Invalid YAML configuration: workspaces.perso-demo: missing field `path`."
                    .to_owned()
            )),
            Some(
                "WARNING: stored YAML configuration is invalid (Invalid YAML configuration: workspaces.perso-demo: missing field `path`.); import a valid YAML configuration from the menu to replace it."
                    .to_owned()
            )
        );
    }

    #[test]
    fn yaml_projection_uses_workspace_and_portfolio_aliases_as_store_addresses() {
        let root =
            std::env::temp_dir().join(format!("ibkr-flex-yaml-projection-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let yaml = format!(
            "schema_version: 1.0.1\nworkspaces:\n  personal:\n    path: {}\n    portfolios:\n      - alias: cto\n        portfolio_type: live\n        flex_queries:\n          cash: 42\n        flex_token: test-secret\n",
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
