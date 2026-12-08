use crate::{
    Result, collection_store, config::DEFAULT_ARCHIVE_ROOT, fetch::download_report,
    validate::validate_csv,
};
use chrono::{Datelike, NaiveDate, Utc};
use ibkr_flex_core::{
    SynchronizationStrategy, export_collection_configurations, parse_collection_configurations,
    preview_synchronization,
};
use keronext_vault_core::EncryptedVault;
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const IBKR_MAX_DAYS: i64 = 365;
const FETCH_OPTIONS: &[&str] = &[
    "--uuid",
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
const DEFAULT_VAULT_FILE: &str = "ibkr-flex.secrets";

const USAGE: &str = "Usage: ibkr-flex-cli [interactive | fetch | validate | list | config]";

#[derive(Clone, Debug, Eq, PartialEq)]
struct DateRange {
    start: NaiveDate,
    end: NaiveDate,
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
            "Résumé : {} téléchargé(s), {} déjà présent(s), {} échec(s).",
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
            Err(error) => self.failed.push(format!("{query_type} : {error}")),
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
        [command, file, options @ ..] if command == "export" => config_export(file, options),
        [command, options @ ..] if command == "complete-tokens" => config_complete_tokens(options),
        _ => Err("Usage : ibkr-flex-cli config import CONFIG.csv --vault-file FILE --passphrase-env VARIABLE [--strategy merge|replace --confirm APPLY] | config export CONFIG.csv --vault-file FILE --passphrase-env VARIABLE | config complete-tokens --vault-file FILE --passphrase-env VARIABLE".to_owned()),
    }
}

fn config_import(file: &str, options: &[String]) -> Result<()> {
    if !positional_args(options, CONFIG_IMPORT_OPTIONS)?.is_empty() {
        return Err("Argument inattendu pour config import.".to_owned());
    }
    let vault = config_vault(options)?;
    let passphrase = vault_passphrase(options)?;
    let mut imported = parse_collection_configurations(
        &fs::read_to_string(file).map_err(|error| error.to_string())?,
    )?;
    let existing = collection_store::load(&vault, &passphrase)?;
    let strategy = match option(options, "--strategy") {
        Some("merge") => SynchronizationStrategy::Merge,
        Some("replace") => SynchronizationStrategy::Replace,
        Some(_) => return Err("--strategy doit être merge ou replace.".to_owned()),
        None => match choose(
            "Stratégie",
            &[
                "merge — conserver les UUID absents".to_owned(),
                "replace — supprimer les UUID absents".to_owned(),
                "cancel".to_owned(),
            ],
        )? {
            0 => SynchronizationStrategy::Merge,
            1 => SynchronizationStrategy::Replace,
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
                    "Token Flex manquant pour {} ; complétez le CSV ou utilisez le mode interactif.",
                    configuration.portfolio_name
                ));
            }
            let token = secret_prompt(&format!(
                "Token Flex pour {} (laisser vide pour ignorer)",
                configuration.portfolio_name
            ))?;
            configuration.flex_token = (!token.is_empty()).then_some(token);
        }
    }
    let preview = preview_synchronization(&existing, &imported, strategy)?;
    println!(
        "Bilan : {} création(s), {} modification(s), {} suppression(s), {} inchangée(s), {} token(s) manquant(s), {} token(s) modifié(s).",
        preview.creations.len(),
        preview.modifications.len(),
        preview.deletions.len(),
        preview.unchanged.len(),
        preview.missing_tokens.len(),
        preview.modified_tokens.len()
    );
    let confirmed = match option(options, "--strategy") {
        Some(_) => option(options, "--confirm") == Some("APPLY"),
        None => prompt("Appliquer ces opérations ? (oui/non)")?.eq_ignore_ascii_case("oui"),
    };
    if !confirmed {
        return Err("Import annulé ; aucune modification appliquée.".to_owned());
    }
    collection_store::apply(&vault, &passphrase, &imported, strategy)?;
    println!("Configurations importées atomiquement.");
    Ok(())
}

fn config_export(file: &str, options: &[String]) -> Result<()> {
    if !positional_args(options, CONFIG_EXPORT_OPTIONS)?.is_empty() {
        return Err("Argument inattendu pour config export.".to_owned());
    }
    let vault = config_vault(options)?;
    let passphrase = vault_passphrase(options)?;
    let content = export_collection_configurations(&collection_store::load(&vault, &passphrase)?)?;
    fs::write(file, content).map_err(|error| error.to_string())?;
    println!("Configurations exportées sans tokens Flex : {file}");
    Ok(())
}

fn config_complete_tokens(options: &[String]) -> Result<()> {
    if !positional_args(options, CONFIG_COMPLETE_TOKENS_OPTIONS)?.is_empty() {
        return Err("Argument inattendu pour config complete-tokens.".to_owned());
    }
    let vault = config_vault(options)?;
    let passphrase = vault_passphrase(options)?;
    complete_missing_tokens(&vault, &passphrase)
}

async fn interactive(args: &[String]) -> Result<()> {
    if !positional_args(args, INTERACTIVE_OPTIONS)?.is_empty() {
        return Err("Argument inattendu pour le menu interactif.".to_owned());
    }
    let vault_path = option(args, "--vault-file")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_VAULT_FILE));
    let archive_root = option(args, "--root")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_ARCHIVE_ROOT));
    let vault = EncryptedVault::new(&vault_path);
    if !vault_path.exists() {
        return Err("Aucun Store local. Importez d'abord le CSV avec config import.".to_owned());
    }
    let passphrase = existing_passphrase(&vault)?;
    loop {
        println!("\nIBKR Flex — menu");
        let action = choose(
            "Choix",
            &[
                "Télécharger les rapports du dernier mois complet".to_owned(),
                "Compléter les tokens Flex manquants".to_owned(),
                "Voir les portefeuilles et les Flex Queries".to_owned(),
                "Quitter".to_owned(),
            ],
        )?;
        match action {
            0 => download_collection_reports(&vault, &passphrase, &archive_root).await?,
            1 => complete_missing_tokens(&vault, &passphrase)?,
            2 => print_configurations(&collection_store::load(&vault, &passphrase)?)?,
            3 => return Ok(()),
            _ => unreachable!("choice is validated"),
        }
    }
}

async fn download_collection_reports(
    vault: &EncryptedVault,
    passphrase: &str,
    archive_root: &Path,
) -> Result<()> {
    let configurations = collection_store::load(vault, passphrase)?;
    if configurations.is_empty() {
        return Err("Aucune configuration dans le Store.".to_owned());
    }
    let configuration_index = choose(
        "Portfolio",
        &configurations
            .iter()
            .map(|configuration| {
                format!("{} ({})", configuration.portfolio_name, configuration.uuid)
            })
            .collect::<Vec<_>>(),
    )?;
    let configuration = &configurations[configuration_index];
    let selection = choose(
        "Rapports",
        &[
            "Tous les rapports configurés".to_owned(),
            "Un seul rapport".to_owned(),
        ],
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
    let token = configuration
        .flex_token
        .clone()
        .ok_or_else(|| format!("Token Flex manquant pour {}.", configuration.portfolio_name))?;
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
            println!("Pause de 2 secondes imposée par la limite IBKR…");
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
    summary.print();
    if summary.failed.is_empty() {
        Ok(())
    } else {
        Err("Un ou plusieurs rapports n'ont pas pu être téléchargés.".to_owned())
    }
}

fn complete_missing_tokens(vault: &EncryptedVault, passphrase: &str) -> Result<()> {
    let mut configurations = collection_store::load(vault, passphrase)?;
    for configuration in configurations
        .iter_mut()
        .filter(|configuration| configuration.flex_token.is_none())
    {
        let token = secret_prompt(&format!(
            "Token Flex pour {} (laisser vide pour ignorer)",
            configuration.portfolio_name
        ))?;
        configuration.flex_token = (!token.is_empty()).then_some(token);
    }
    collection_store::apply(
        vault,
        passphrase,
        &configurations,
        SynchronizationStrategy::Merge,
    )?;
    println!("Tokens Flex manquants complétés.");
    Ok(())
}

fn choose_period() -> Result<DateRange> {
    let selected = choose(
        "Période",
        &[
            "Dernier mois civil complet".to_owned(),
            "Un mois civil (AAAA-MM)".to_owned(),
            "Une période personnalisée (AAAA-MM-JJ à AAAA-MM-JJ)".to_owned(),
        ],
    )?;
    match selected {
        0 => Ok(last_complete_month()),
        1 => parse_date_spec(&prompt("Mois")?),
        2 => date_range_from_bounds(
            &prompt("Date de début")?,
            &prompt("Date de fin")?,
            IBKR_MAX_DAYS,
        ),
        _ => unreachable!("choice is validated"),
    }
}

fn existing_passphrase(vault: &EncryptedVault) -> Result<String> {
    let passphrase = secret_prompt("Mot de passe du coffre IBKR (masqué)")?;
    vault
        .references(&passphrase)
        .map_err(|_| "Mot de passe incorrect ou coffre illisible.".to_owned())?;
    Ok(passphrase)
}

fn secret_prompt(label: &str) -> Result<String> {
    rpassword::prompt_password(format!("{label} : "))
        .map_err(|_| "Entrée terminal indisponible.".to_owned())
}

fn prompt(label: &str) -> Result<String> {
    print!("{label} : ");
    io::stdout()
        .flush()
        .map_err(|_| "Sortie terminal indisponible.".to_owned())?;
    let mut value = String::new();
    io::stdin()
        .read_line(&mut value)
        .map_err(|_| "Entrée terminal indisponible.".to_owned())?;
    Ok(value.trim().to_owned())
}

fn choose(label: &str, values: &[String]) -> Result<usize> {
    for (index, value) in values.iter().enumerate() {
        println!("{}. {}", index + 1, value);
    }
    print!("{label} : ");
    io::stdout()
        .flush()
        .map_err(|_| "Sortie terminal indisponible.")?;
    let mut input = String::new();
    io::stdin()
        .read_line(&mut input)
        .map_err(|_| "Entrée terminal indisponible.")?;
    input
        .trim()
        .parse::<usize>()
        .ok()
        .and_then(|value| value.checked_sub(1))
        .filter(|index| *index < values.len())
        .ok_or_else(|| "Choix invalide.".to_owned())
}

fn config_vault(args: &[String]) -> Result<EncryptedVault> {
    let file = option(args, "--vault-file").ok_or("--vault-file est requis.")?;
    Ok(EncryptedVault::new(file))
}

fn vault_passphrase(args: &[String]) -> Result<String> {
    let variable = option(args, "--passphrase-env").ok_or("--passphrase-env est requis.")?;
    env::var(variable).map_err(|_| "La variable de mot de passe du coffre est absente.".to_owned())
}

fn list(args: &[String]) -> Result<()> {
    match args {
        [resource, options @ ..] if resource == "flex" => list_flex(options),
        _ => Err("Usage : ibkr-flex-cli list flex".to_owned()),
    }
}

fn list_flex(args: &[String]) -> Result<()> {
    let positional = positional_args(args, LIST_OPTIONS)?;
    if !positional.is_empty() {
        return Err(format!(
            "Argument inattendu pour list flex : {}.",
            positional[0]
        ));
    }
    let vault = config_vault(args)?;
    let passphrase = vault_passphrase(args)?;
    print_configurations(&collection_store::load(&vault, &passphrase)?)
}

fn print_configurations(configurations: &[ibkr_flex_core::CollectionConfiguration]) -> Result<()> {
    if configurations.is_empty() {
        return Err("Aucune configuration dans le Store.".to_owned());
    }
    for configuration in configurations {
        println!("Portfolio : {}", configuration.portfolio_name);
        println!("UUID : {}", configuration.uuid);
        println!("Compte IBKR : {}", configuration.ibkr_account_id);
        println!(
            "Token Flex : {}",
            if configuration.flex_token.is_some() {
                "présent"
            } else {
                "manquant"
            }
        );
        println!("Flex Queries disponibles :");
        for (query_type, query_id) in &configuration.query_ids {
            println!("- {query_type}: {query_id}");
        }
    }
    Ok(())
}

async fn fetch(args: &[String]) -> Result<()> {
    let query_type = args.first().ok_or("Le type de Flex Query est requis.")?;
    if query_type.starts_with("--") {
        return Err("Le type de Flex Query est requis.".to_owned());
    }
    let positional = positional_args(&args[1..], FETCH_OPTIONS)?;
    if !positional.is_empty() {
        return Err(format!(
            "Argument inattendu pour fetch : {}.",
            positional[0]
        ));
    }
    let date_range = date_range(args)?;
    let uuid = option(args, "--uuid").ok_or("--uuid est requis.")?;
    let (query_id, token, root) = fetch_configuration(args, uuid, query_type)?;

    download_and_archive(
        query_type,
        query_id,
        token,
        root,
        Some(uuid.to_owned()),
        &date_range,
    )
    .await
    .map(|_| ())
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
            "Rapport déjà présent, téléchargement ignoré : {}",
            destination.display()
        );
        return Ok(false);
    }
    let csv = download_report(&token, &query_id, date_range.start, date_range.end).await?;
    fs::create_dir_all(destination.parent().expect("file has parent"))
        .map_err(|error| error.to_string())?;
    fs::write(&destination, csv).map_err(|error| error.to_string())?;
    println!("Rapport enregistré : {}", destination.display());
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
    root.push(date_range.end.format("%Y").to_string());
    root.push(&date_range.filename);
    root
}

fn fetch_configuration(
    args: &[String],
    uuid: &str,
    query_type: &str,
) -> Result<(String, String, PathBuf)> {
    let vault = config_vault(args)?;
    let passphrase = vault_passphrase(args)?;
    let configuration = collection_store::load(&vault, &passphrase)?
        .into_iter()
        .find(|configuration| configuration.uuid == uuid)
        .ok_or_else(|| format!("Configuration inconnue : {uuid}."))?;
    let query_id = configuration
        .query_ids
        .get(query_type)
        .ok_or_else(|| format!("Flex Query inconnue pour {uuid} : {query_type}"))?;
    let root = option(args, "--root")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_ARCHIVE_ROOT));
    Ok((
        query_id.to_string(),
        configuration
            .flex_token
            .ok_or_else(|| format!("Token Flex manquant pour {uuid}."))?,
        root,
    ))
}

fn validate(args: &[String]) -> Result<()> {
    let query_type = option(args, "--type").ok_or("--type est requis.")?;
    let positional = positional_args(args, VALIDATE_OPTIONS)?;
    let file = match positional.as_slice() {
        [file] => *file,
        [] => return Err("Le fichier CSV est requis.".to_owned()),
        _ => return Err("Un seul fichier CSV doit être fourni.".to_owned()),
    };
    let schema_dir = option(args, "--schema-dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("schemas/flex"));
    let result = validate_csv(Path::new(file), &schema_dir, query_type)?;

    if !result.strict_columns {
        println!("WARNING: schéma sans colonnes strictes ; seule la section est validée.");
    }
    if result.data_rows == 0 {
        eprintln!("WARNING: le rapport ne contient aucune ligne de données.");
    }
    println!(
        "Validation réussie : {file} (schéma v{})",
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
                return Err(format!("Option inconnue : {argument}."));
            }
            if !seen_options.insert(argument.as_str()) {
                return Err(format!("Option fournie plusieurs fois : {argument}."));
            }
            let value = args
                .get(index + 1)
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| format!("Une valeur est requise pour {argument}."))?;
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
            return Err("--date ne peut pas être combiné avec --from ou --to.".to_owned());
        }
        (Some(date), None, None) => parse_date_spec(date)?,
        (None, Some(date_start), Some(date_end)) => {
            date_range_from_bounds(date_start, date_end, max_days)?
        }
        (None, None, None) => last_complete_month(),
        _ => return Err("--from et --to doivent être fournis ensemble.".to_owned()),
    };
    Ok(range)
}

fn date_range_from_bounds(start: &str, end: &str, max_days: i64) -> Result<DateRange> {
    let start = parse_day(start, "--from")?;
    let end = parse_day(end, "--to")?;
    if end < start {
        return Err("La date de fin doit être postérieure ou égale à la date de début.".to_owned());
    }
    let days = (end - start).num_days() + 1;
    if days > max_days {
        return Err(format!(
            "La période demandée couvre {days} jours, au-delà de la limite de {max_days} jours."
        ));
    }
    let filename = if start == end {
        format!("{}.csv", start.format("%Y-%m-%d"))
    } else {
        format!(
            "{}_to_{}.csv",
            start.format("%Y-%m-%d"),
            end.format("%Y-%m-%d")
        )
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
                .map_err(|_| "--date doit être YYYY, YYYY-MM ou YYYY-MM-DD.".to_owned())?;
            let start = NaiveDate::from_ymd_opt(year, 1, 1)
                .ok_or("--date doit être YYYY, YYYY-MM ou YYYY-MM-DD.")?;
            Ok(DateRange {
                start,
                end: NaiveDate::from_ymd_opt(year, 12, 31).expect("valid date"),
                filename: format!("{value}.csv"),
            })
        }
        7 => {
            let start = NaiveDate::parse_from_str(&format!("{value}-01"), "%Y-%m-%d")
                .map_err(|_| "--date doit être YYYY, YYYY-MM ou YYYY-MM-DD.".to_owned())?;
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
        _ => Err("--date doit être YYYY, YYYY-MM ou YYYY-MM-DD.".to_owned()),
    }
}

fn parse_max_days(value: &str) -> Result<i64> {
    let days = value
        .parse::<i64>()
        .map_err(|_| "--max-days doit être un entier entre 1 et 365.".to_owned())?;
    if !(1..=IBKR_MAX_DAYS).contains(&days) {
        return Err("--max-days doit être un entier entre 1 et 365.".to_owned());
    }
    Ok(days)
}

fn parse_day(value: &str, option_name: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .map_err(|_| format!("{option_name} doit être YYYY-MM-DD."))
}

fn last_complete_month() -> DateRange {
    let today = Utc::now().date_naive();
    let current = NaiveDate::from_ymd_opt(today.year(), today.month(), 1).expect("valid month");
    let start = if current.month() == 1 {
        NaiveDate::from_ymd_opt(current.year() - 1, 12, 1).expect("valid month")
    } else {
        NaiveDate::from_ymd_opt(current.year(), current.month() - 1, 1).expect("valid month")
    };
    DateRange {
        end: last_day(start),
        filename: format!("{}.csv", start.format("%Y-%m")),
        start,
    }
}

fn last_day(month: NaiveDate) -> NaiveDate {
    let next = if month.month() == 12 {
        NaiveDate::from_ymd_opt(month.year() + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(month.year(), month.month() + 1, 1)
    };
    next.expect("valid month").pred_opt().expect("valid day")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_month_and_day_date_specs() {
        let month = parse_date_spec("2026-08").expect("valid month");
        assert_eq!(month.start, NaiveDate::from_ymd_opt(2026, 8, 1).unwrap());
        assert_eq!(month.end, NaiveDate::from_ymd_opt(2026, 8, 31).unwrap());

        let day = parse_date_spec("2025-08-03").expect("valid day");
        assert_eq!(day.start, NaiveDate::from_ymd_opt(2025, 8, 3).unwrap());
        assert_eq!(day.end, NaiveDate::from_ymd_opt(2025, 8, 3).unwrap());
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
    fn accepts_a_custom_period_for_the_interactive_menu() {
        assert_eq!(
            date_range_from_bounds("2026-08-03", "2026-08-10", IBKR_MAX_DAYS).unwrap(),
            DateRange {
                start: NaiveDate::from_ymd_opt(2026, 8, 3).unwrap(),
                end: NaiveDate::from_ymd_opt(2026, 8, 10).unwrap(),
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
        summary.record(
            "nav_base",
            Err("IBKR temporairement indisponible".to_owned()),
        );
        assert_eq!(
            summary.downloaded + summary.already_present + summary.failed.len(),
            4
        );
        assert_eq!(
            summary.failed,
            ["nav_base : IBKR temporairement indisponible"]
        );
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
    fn configuration_fetches_are_archived_by_uuid_query_and_year() {
        let root = PathBuf::from("data");
        let date_range = DateRange {
            start: NaiveDate::from_ymd_opt(2026, 11, 1).unwrap(),
            end: NaiveDate::from_ymd_opt(2026, 11, 30).unwrap(),
            filename: "2026-11.csv".to_owned(),
        };
        let destination = archive_destination(root, Some("perso".to_owned()), "cash", &date_range);
        assert_eq!(
            destination,
            PathBuf::from("data/perso/cash/2026/2026-11.csv")
        );
    }
}
