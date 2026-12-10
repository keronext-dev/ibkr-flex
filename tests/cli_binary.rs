use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    process::Command,
    sync::{Arc, Mutex},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

const FLEX_TOKEN: &str = "test-flex-secret";
const PASSPHRASE: &str = "test-vault-passphrase";
const PASSPHRASE_ENV: &str = "IBKR_FLEX_STORE_PASSPHRASE";

fn temporary_directory() -> std::path::PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after epoch")
        .as_nanos();
    let directory = std::env::temp_dir().join(format!(
        "ibkr-flex-cli-é space-{}-{unique}",
        std::process::id()
    ));
    fs::create_dir_all(&directory).expect("create temporary directory");
    directory
}

fn command() -> Command {
    Command::new(env!("CARGO_BIN_EXE_ibkr-flex-cli"))
}

fn cash_csv() -> String {
    [
        "ClientAccountID",
        "AccountAlias",
        "Model",
        "CurrencyPrimary",
        "FXRateToBase",
        "AssetClass",
        "SubCategory",
        "Symbol",
        "Description",
        "Conid",
        "SecurityID",
        "SecurityIDType",
        "CUSIP",
        "ISIN",
        "FIGI",
        "ListingExchange",
        "UnderlyingConid",
        "UnderlyingSymbol",
        "UnderlyingSecurityID",
        "UnderlyingListingExchange",
        "Issuer",
        "IssuerCountryCode",
        "Multiplier",
        "Strike",
        "Expiry",
        "Put/Call",
        "PrincipalAdjustFactor",
        "Date/Time",
        "SettleDate",
        "AvailableForTradingDate",
        "Amount",
        "Type",
        "TradeID",
        "Code",
        "TransactionID",
        "ReportDate",
        "ExDate",
        "ClientReference",
        "ActionID",
        "LevelOfDetail",
        "SerialNumber",
        "DeliveryType",
        "CommodityType",
        "Fineness",
        "Weight",
    ]
    .join(",")
        + "\n"
}

struct MockFlexService {
    base_url: String,
    requests: Arc<Mutex<Vec<String>>>,
    thread: thread::JoinHandle<()>,
}

impl MockFlexService {
    fn start(responses: Vec<String>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock Flex service");
        let base_url = format!("http://{}", listener.local_addr().expect("mock address"));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let received_requests = Arc::clone(&requests);
        let thread = thread::spawn(move || {
            for body in responses {
                let (mut stream, _) = listener.accept().expect("accept mock request");
                let mut request = Vec::new();
                loop {
                    let mut buffer = [0; 1024];
                    let size = stream.read(&mut buffer).expect("read mock request");
                    if size == 0 {
                        break;
                    }
                    request.extend_from_slice(&buffer[..size]);
                    if request.windows(4).any(|window| window == b"\r\n\r\n") {
                        break;
                    }
                }
                received_requests
                    .lock()
                    .expect("lock mock requests")
                    .push(String::from_utf8(request).expect("request UTF-8"));
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .expect("write mock response");
            }
        });
        Self {
            base_url,
            requests,
            thread,
        }
    }

    fn finish(self) -> Vec<String> {
        self.thread.join().expect("join mock Flex service");
        Arc::try_unwrap(self.requests)
            .expect("no other mock references")
            .into_inner()
            .expect("read mock requests")
    }
}

#[test]
fn binary_exposes_help_version_and_a_secret_safe_configuration_workflow() {
    let directory = temporary_directory();
    let configuration = directory.join("configuration é.csv");
    let vault = directory.join("vault é.secrets");
    let exported = directory.join("export é.csv");
    let header =
        "schema_version,uuid,account,account_type,flex_token,flex_query,api_key,is_flex_token";
    let row = format!(
        "1,550e8400-e29b-41d4-a716-446655440000,Portefeuille démo,live,{FLEX_TOKEN},cash,100000001,yes"
    );
    fs::write(&configuration, format!("{header}\n{row}\n")).expect("write configuration");

    let version = command().arg("--version").output().expect("run version");
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8(version.stdout)
            .expect("version UTF-8")
            .trim(),
        format!("ibkr-flex-cli {}", env!("CARGO_PKG_VERSION"))
    );

    let help = command().arg("--help").output().expect("run help");
    assert!(help.status.success());
    assert!(
        String::from_utf8(help.stdout)
            .expect("help UTF-8")
            .contains("Usage: ibkr-flex-cli")
    );

    let invalid = command()
        .arg("not-a-command")
        .output()
        .expect("run invalid command");
    assert_eq!(invalid.status.code(), Some(1));
    assert!(
        String::from_utf8(invalid.stderr)
            .expect("invalid-command error UTF-8")
            .starts_with("Error: Usage: ibkr-flex-cli")
    );

    let imported = command()
        .args([
            "config",
            "import",
            configuration.to_str().expect("configuration path UTF-8"),
            "--vault-file",
            vault.to_str().expect("vault path UTF-8"),
            "--passphrase-env",
            PASSPHRASE_ENV,
            "--strategy",
            "merge",
            "--confirm",
            "APPLY",
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .output()
        .expect("import configuration");
    assert!(imported.status.success());
    assert!(!String::from_utf8_lossy(&imported.stdout).contains(FLEX_TOKEN));
    assert!(!String::from_utf8_lossy(&imported.stderr).contains(FLEX_TOKEN));

    let listed = command()
        .args([
            "list",
            "flex",
            "--vault-file",
            vault.to_str().expect("vault path UTF-8"),
            "--passphrase-env",
            PASSPHRASE_ENV,
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .output()
        .expect("list configurations");
    assert!(listed.status.success());
    let listed_stdout = String::from_utf8(listed.stdout).expect("list UTF-8");
    assert!(listed_stdout.contains("Portefeuille démo"));
    assert!(listed_stdout.contains("Flex token: present"));
    assert!(!listed_stdout.contains(FLEX_TOKEN));

    let exported_result = command()
        .args([
            "config",
            "export",
            exported.to_str().expect("export path UTF-8"),
            "--vault-file",
            vault.to_str().expect("vault path UTF-8"),
            "--passphrase-env",
            PASSPHRASE_ENV,
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .output()
        .expect("export configuration");
    assert!(exported_result.status.success());
    assert!(
        !fs::read_to_string(&exported)
            .expect("read exported configuration")
            .contains(FLEX_TOKEN)
    );

    fs::remove_dir_all(&directory).expect("remove temporary directory");
}

#[test]
fn binary_downloads_and_archives_a_flex_report_from_a_local_http_service() {
    let directory = temporary_directory();
    let configuration = directory.join("configuration.csv");
    let vault = directory.join("vault.secrets");
    let archive_root = directory.join("downloads é space");
    let workspace_csv = directory.join("workspace.csv");
    let header =
        "schema_version,uuid,account,account_type,flex_token,flex_query,api_key,is_flex_token";
    let row = format!(
        "1,550e8400-e29b-41d4-a716-446655440000,Portefeuille démo,live,{FLEX_TOKEN},cash,100000001,yes"
    );
    fs::write(&configuration, format!("{header}\n{row}\n")).expect("write configuration");

    let imported = command()
        .args([
            "config",
            "import",
            configuration.to_str().expect("configuration path UTF-8"),
            "--vault-file",
            vault.to_str().expect("vault path UTF-8"),
            "--passphrase-env",
            PASSPHRASE_ENV,
            "--strategy",
            "merge",
            "--confirm",
            "APPLY",
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .status()
        .expect("import configuration");
    assert!(imported.success());

    fs::create_dir_all(&archive_root).expect("create workspace root");
    fs::write(
        &workspace_csv,
        format!(
            "workspace,path,uuid,regex\nlocal,{},550e8400-e29b-41d4-a716-446655440000,^Portefeuille démo$\n",
            archive_root.to_str().expect("workspace path UTF-8")
        ),
    )
    .expect("write workspace rules");
    let workspace_imported = command()
        .args([
            "config",
            "workspace",
            "import",
            workspace_csv.to_str().expect("workspace CSV path UTF-8"),
            "--vault-file",
            vault.to_str().expect("vault path UTF-8"),
            "--passphrase-env",
            PASSPHRASE_ENV,
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .status()
        .expect("import workspace rules");
    assert!(workspace_imported.success());

    let service = MockFlexService::start(vec![
        "<FlexStatementResponse><Status>Success</Status><ReferenceCode>reference-1</ReferenceCode></FlexStatementResponse>".to_owned(),
        cash_csv(),
    ]);
    let downloaded = command()
        .args([
            "fetch",
            "cash",
            "--uuid",
            "550e8400-e29b-41d4-a716-446655440000",
            "--date",
            "2026-08",
            "--vault-file",
            vault.to_str().expect("vault path UTF-8"),
            "--passphrase-env",
            PASSPHRASE_ENV,
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .env("IBKR_FLEX_BASE_URL", &service.base_url)
        .output()
        .expect("download report");
    assert!(downloaded.status.success());
    assert!(!String::from_utf8_lossy(&downloaded.stdout).contains(FLEX_TOKEN));
    assert!(!String::from_utf8_lossy(&downloaded.stderr).contains(FLEX_TOKEN));

    let destination = archive_root
        .join("Portefeuille démo")
        .join("cash")
        .join("2026")
        .join("flex.100000001.Cash.20260801.20260831.csv");
    assert_eq!(
        fs::read_to_string(destination).expect("read archived report"),
        cash_csv()
    );

    let requests = service.finish();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].contains("GET /SendRequest?"));
    assert!(requests[0].contains("t=test-flex-secret"));
    assert!(requests[0].contains("q=100000001"));
    assert!(requests[0].contains("fd=20260801"));
    assert!(requests[0].contains("td=20260831"));
    assert!(requests[1].contains("GET /GetStatement?"));
    assert!(requests[1].contains("q=reference-1"));

    fs::remove_dir_all(&directory).expect("remove temporary directory");
}

#[test]
fn binary_inventories_months_per_workspace_and_reports_excluded_files() {
    const UUID: &str = "550e8400-e29b-41d4-a716-446655440000";

    let directory = temporary_directory();
    let configuration = directory.join("configuration.csv");
    let vault = directory.join("vault.secrets");
    let first_root = directory.join("first-workspace");
    let second_root = directory.join("second-workspace");
    let workspace_csv = directory.join("workspace.csv");
    fs::write(
        &configuration,
        format!(
            "schema_version,uuid,account,account_type,flex_token,flex_query,api_key,is_flex_token\n1,{UUID},perso,live,{FLEX_TOKEN},cash,100000001,yes\n"
        ),
    )
    .expect("write configuration");
    for root in [&first_root, &second_root] {
        fs::create_dir_all(root.join("perso/cash/2026")).expect("create workspace directory");
    }
    fs::write(
        &workspace_csv,
        format!(
            "workspace,path,uuid,regex\nfirst,{},{},\nsecond,{},{},\n",
            first_root.display(),
            UUID,
            second_root.display(),
            UUID,
        ),
    )
    .expect("write workspace rules");

    let imported = command()
        .args([
            "config",
            "import",
            configuration.to_str().expect("configuration path UTF-8"),
            "--vault-file",
            vault.to_str().expect("vault path UTF-8"),
            "--passphrase-env",
            PASSPHRASE_ENV,
            "--strategy",
            "merge",
            "--confirm",
            "APPLY",
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .status()
        .expect("import configuration");
    assert!(imported.success());
    let imported_rules = command()
        .args([
            "config",
            "workspace",
            "import",
            workspace_csv.to_str().expect("workspace path UTF-8"),
            "--vault-file",
            vault.to_str().expect("vault path UTF-8"),
            "--passphrase-env",
            PASSPHRASE_ENV,
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .status()
        .expect("import workspace rules");
    assert!(imported_rules.success());
    let all_match = command()
        .args([
            "config",
            "workspace",
            "strategy",
            "ALL_MATCH",
            "--vault-file",
            vault.to_str().expect("vault path UTF-8"),
            "--passphrase-env",
            PASSPHRASE_ENV,
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .status()
        .expect("configure ALL_MATCH");
    assert!(all_match.success());

    fs::write(
        first_root.join("perso/cash/2026/flex.100000001.Cash.20260801.20260831.csv"),
        cash_csv(),
    )
    .expect("write first monthly report");
    fs::write(
        first_root.join("perso/cash/2026/user-copy-20260804-20260831.csv"),
        cash_csv(),
    )
    .expect("write duplicate monthly report");
    fs::write(
        second_root.join("perso/cash/2026/user-file-20260704-20260731.csv"),
        cash_csv(),
    )
    .expect("write second monthly report");
    fs::write(
        first_root.join("perso/cash/2026/history-20260731-20260801.csv"),
        cash_csv(),
    )
    .expect("write multi-month report");
    fs::write(
        second_root.join("perso/cash/2026/no-period.csv"),
        cash_csv(),
    )
    .expect("write non-conforming report");

    let inventory = command()
        .args([
            "inventory",
            "--vault-file",
            vault.to_str().expect("vault path UTF-8"),
            "--passphrase-env",
            PASSPHRASE_ENV,
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .output()
        .expect("build monthly inventory");
    assert_eq!(inventory.status.code(), Some(1));
    let stdout = String::from_utf8(inventory.stdout).expect("inventory stdout UTF-8");
    let stderr = String::from_utf8(inventory.stderr).expect("inventory stderr UTF-8");
    assert!(
        stdout.contains(
            "Monthly inventory: 2 available unit(s), 2 issue(s), 1 duplicate warning(s)."
        ),
        "unexpected inventory stdout: {stdout}"
    );
    assert!(stdout.contains("AVAILABLE first / perso / cash / 202608"));
    assert!(stdout.contains("AVAILABLE second / perso / cash / 202607"));
    assert!(stderr.contains("multi-month file excluded from monthly inventory."));
    assert!(stderr.contains("filename must contain exactly two YYYYMMDD dates."));
    assert!(stderr.contains("WARNING multiple valid files for first / perso / cash / 202608:"));
    assert!(stderr.contains("flex.100000001.Cash.20260801.20260831.csv"));
    assert!(stderr.contains("user-copy-20260804-20260831.csv"));

    fs::remove_dir_all(&directory).expect("remove temporary directory");
}

#[test]
fn binary_synchronizes_uuid_and_regex_workspace_rules_atomically() {
    const UUID: &str = "550e8400-e29b-41d4-a716-446655440000";

    let directory = temporary_directory();
    let input = directory.join("input");
    let vault = directory.join("vault.secrets");
    let uuid_root = directory.join("uuid-workspace");
    let regex_root = directory.join("regex-workspace");
    let both_root = directory.join("both-workspace");
    fs::create_dir_all(&input).expect("create input directory");
    for root in [&uuid_root, &regex_root, &both_root] {
        fs::create_dir_all(root).expect("create workspace root");
    }
    fs::write(
        input.join("perso.csv"),
        format!("account;account_type;flex_query;api_key;uuid\nperso;live;cash;100000001;{UUID}\n"),
    )
    .expect("write configuration CSV");
    let workspace_csv = directory.join("workspace.csv");
    fs::write(
        &workspace_csv,
        format!(
            "workspace,path,uuid,regex\nby-uuid,{},{},\nby-regex,{},,^perso$\nboth,{},{},^perso$\n",
            uuid_root.display(),
            UUID,
            regex_root.display(),
            both_root.display(),
            UUID,
        ),
    )
    .expect("write workspace CSV");

    let synchronized = command()
        .args([
            "config",
            "sync-directory",
            input.to_str().expect("input path UTF-8"),
            "--vault-file",
            vault.to_str().expect("vault path UTF-8"),
            "--passphrase-env",
            PASSPHRASE_ENV,
            "--confirm",
            "APPLY",
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .output()
        .expect("synchronize configuration and rules");
    assert!(synchronized.status.success());

    let first_match = command()
        .args([
            "list",
            "flex",
            "--vault-file",
            vault.to_str().expect("vault path UTF-8"),
            "--passphrase-env",
            PASSPHRASE_ENV,
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .output()
        .expect("list first-match destinations");
    assert!(first_match.status.success());
    let first_match_stdout = String::from_utf8(first_match.stdout).expect("list stdout UTF-8");
    assert!(first_match_stdout.contains("- perso: by-uuid"));

    let strategy = command()
        .args([
            "config",
            "workspace",
            "strategy",
            "ALL_MATCH",
            "--vault-file",
            vault.to_str().expect("vault path UTF-8"),
            "--passphrase-env",
            PASSPHRASE_ENV,
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .output()
        .expect("set ALL_MATCH strategy");
    assert!(strategy.status.success());

    let all_match = command()
        .args([
            "list",
            "flex",
            "--vault-file",
            vault.to_str().expect("vault path UTF-8"),
            "--passphrase-env",
            PASSPHRASE_ENV,
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .output()
        .expect("list all-match destinations");
    assert!(all_match.status.success());
    assert!(
        String::from_utf8(all_match.stdout)
            .expect("list stdout UTF-8")
            .contains("- perso: by-uuid, by-regex, both")
    );

    let updated_root = directory.join("updated-workspace");
    fs::create_dir_all(&updated_root).expect("create updated workspace root");
    fs::write(
        &workspace_csv,
        format!(
            "workspace,path,uuid,regex\nrenamed-and-moved,{},{},^perso$\n",
            updated_root.display(),
            UUID,
        ),
    )
    .expect("write updated workspace CSV");
    let updated = command()
        .args([
            "config",
            "sync-directory",
            input.to_str().expect("input path UTF-8"),
            "--vault-file",
            vault.to_str().expect("vault path UTF-8"),
            "--passphrase-env",
            PASSPHRASE_ENV,
            "--confirm",
            "APPLY",
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .output()
        .expect("synchronize updated workspace rules");
    assert!(updated.status.success());

    let updated_destinations = command()
        .args([
            "list",
            "flex",
            "--vault-file",
            vault.to_str().expect("vault path UTF-8"),
            "--passphrase-env",
            PASSPHRASE_ENV,
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .output()
        .expect("list updated destinations");
    assert!(updated_destinations.status.success());
    let updated_stdout = String::from_utf8(updated_destinations.stdout).expect("list stdout UTF-8");
    assert!(updated_stdout.contains("renamed-and-moved"));
    assert!(updated_stdout.contains(&updated_root.display().to_string()));
    assert!(updated_stdout.contains("- perso: renamed-and-moved"));
    assert!(!updated_stdout.contains("by-uuid"));
    assert!(!updated_stdout.contains("by-regex"));
    assert!(!updated_stdout.contains("both"));

    fs::write(
        &workspace_csv,
        format!(
            "workspace,path,uuid,regex\ninvalid,{},650e8400-e29b-41d4-a716-446655440000,\n",
            uuid_root.display()
        ),
    )
    .expect("write invalid workspace CSV");
    let rejected = command()
        .args([
            "config",
            "sync-directory",
            input.to_str().expect("input path UTF-8"),
            "--vault-file",
            vault.to_str().expect("vault path UTF-8"),
            "--passphrase-env",
            PASSPHRASE_ENV,
            "--confirm",
            "APPLY",
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .output()
        .expect("reject invalid workspace synchronization");
    assert_eq!(rejected.status.code(), Some(1));
    assert!(
        String::from_utf8(rejected.stderr)
            .expect("synchronization error UTF-8")
            .contains("Unknown configuration UUID")
    );

    let still_persisted = command()
        .args([
            "list",
            "flex",
            "--vault-file",
            vault.to_str().expect("vault path UTF-8"),
            "--passphrase-env",
            PASSPHRASE_ENV,
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .output()
        .expect("list destinations after rejected sync");
    assert!(still_persisted.status.success());
    assert!(
        String::from_utf8(still_persisted.stdout)
            .expect("list stdout UTF-8")
            .contains("- perso: renamed-and-moved")
    );

    fs::remove_dir_all(&directory).expect("remove temporary directory");
}

#[test]
fn binary_validates_a_report_and_reports_schema_errors() {
    let directory = temporary_directory();
    let schema_directory = directory.join("schemas é space");
    let cash_schema_directory = schema_directory.join("cash");
    fs::create_dir_all(&cash_schema_directory).expect("create schema directory");
    fs::write(
        cash_schema_directory.join("v1.json"),
        r#"{
  "date_start": "2000-01-01",
  "date_end": null,
  "version_number": "test-v1",
  "sections": [],
  "columns": ["ClientAccountID", "Amount"]
}"#,
    )
    .expect("write schema");

    let valid_report = directory.join("2026-08.csv");
    fs::write(&valid_report, "ClientAccountID,Amount\nU1234567,42.00\n")
        .expect("write valid report");
    let valid = command()
        .args([
            "validate",
            valid_report.to_str().expect("report path UTF-8"),
            "--type",
            "cash",
            "--schema-dir",
            schema_directory.to_str().expect("schema path UTF-8"),
        ])
        .output()
        .expect("validate report");
    assert!(valid.status.success());
    assert!(
        String::from_utf8(valid.stdout)
            .expect("validation stdout UTF-8")
            .contains("Validation succeeded:")
    );

    let invalid_report = directory.join("2026-09.csv");
    fs::write(
        &invalid_report,
        "ClientAccountID,Unexpected\nU1234567,42.00\n",
    )
    .expect("write invalid report");
    let invalid = command()
        .args([
            "validate",
            invalid_report.to_str().expect("report path UTF-8"),
            "--type",
            "cash",
            "--schema-dir",
            schema_directory.to_str().expect("schema path UTF-8"),
        ])
        .output()
        .expect("validate invalid report");
    assert_eq!(invalid.status.code(), Some(1));
    assert!(
        String::from_utf8(invalid.stderr)
            .expect("invalid validation stderr UTF-8")
            .starts_with("Error: CSV header does not match the schema:")
    );

    fs::remove_dir_all(&directory).expect("remove temporary directory");
}
