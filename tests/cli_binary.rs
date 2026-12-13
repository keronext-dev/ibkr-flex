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
    let configuration = directory.join("configuration-ib.yaml");
    let vault = directory.join("vault.secrets");
    let exported = directory.join("export.yaml");
    fs::create_dir_all(directory.join("downloads")).unwrap();
    fs::write(&configuration, format!("schema_version: 1.0.1\nworkspaces:\n  local:\n    path: {}\n    portfolios:\n      - alias: demo\n        portfolio_type: live\n        flex_queries:\n          cash: 100000001\n        flex_token: {FLEX_TOKEN}\n", directory.join("downloads").display())).unwrap();
    let imported = command()
        .args([
            "config",
            "yaml",
            "import",
            configuration.to_str().unwrap(),
            "--vault-file",
            vault.to_str().unwrap(),
            "--passphrase-env",
            PASSPHRASE_ENV,
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .output()
        .unwrap();
    assert!(imported.status.success());
    let default_export = command()
        .args([
            "config",
            "yaml",
            "export",
            exported.to_str().unwrap(),
            "--vault-file",
            vault.to_str().unwrap(),
            "--passphrase-env",
            PASSPHRASE_ENV,
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .output()
        .unwrap();
    assert!(default_export.status.success());
    assert!(!fs::read_to_string(&exported).unwrap().contains(FLEX_TOKEN));
    let secret_export = command()
        .args([
            "config",
            "yaml",
            "export",
            exported.to_str().unwrap(),
            "--include-flex-tokens",
            "--vault-file",
            vault.to_str().unwrap(),
            "--passphrase-env",
            PASSPHRASE_ENV,
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .output()
        .unwrap();
    assert!(secret_export.status.success());
    assert!(fs::read_to_string(&exported).unwrap().contains(FLEX_TOKEN));
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn binary_scans_multiple_csv_files_with_the_configured_semantic_fields() {
    let directory = temporary_directory();
    let config = directory.join("scan.yaml");
    let first = directory.join("cash-one.csv");
    let second = directory.join("cash-two.csv");
    fs::write(
        &config,
        "defaults:\n  fields:\n    account: ClientAccountID\nflex_queries:\n  cash:\n    fields:\n      currency: CurrencyPrimary\n",
    )
    .unwrap();
    fs::write(&first, "ClientAccountID,CurrencyPrimary\nU1,EUR\nU2,\n").unwrap();
    fs::write(&second, "ClientAccountID,CurrencyPrimary\nU1,USD\n").unwrap();
    let output = command()
        .args([
            "scan",
            "--config",
            config.to_str().unwrap(),
            "--flex-query",
            "cash",
            first.to_str().unwrap(),
            second.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "{\n  \"flex_query\": \"cash\",\n  \"fields\": {\n    \"account\": [\n      \"U1\",\n      \"U2\"\n    ],\n    \"currency\": [\n      \"EUR\",\n      \"USD\"\n    ]\n  }\n}\n"
    );
    fs::remove_dir_all(directory).unwrap();
}
#[test]
fn binary_downloads_and_archives_a_flex_report_from_a_local_http_service() {
    let directory = temporary_directory();
    let configuration = directory.join("configuration-ib.yaml");
    let vault = directory.join("vault.secrets");
    let root = directory.join("downloads");
    fs::create_dir_all(&root).unwrap();
    fs::write(&configuration, format!("schema_version: 1.0.1\nworkspaces:\n  local:\n    path: {}\n    portfolios:\n      - alias: demo\n        portfolio_type: live\n        flex_queries:\n          cash: 100000001\n        flex_token: {FLEX_TOKEN}\n",root.display())).unwrap();
    assert!(
        command()
            .args([
                "config",
                "yaml",
                "import",
                configuration.to_str().unwrap(),
                "--vault-file",
                vault.to_str().unwrap(),
                "--passphrase-env",
                PASSPHRASE_ENV
            ])
            .env(PASSPHRASE_ENV, PASSPHRASE)
            .status()
            .unwrap()
            .success()
    );
    let service=MockFlexService::start(vec!["<FlexStatementResponse><Status>Success</Status><ReferenceCode>reference-1</ReferenceCode></FlexStatementResponse>".to_owned(),cash_csv()]);
    assert!(
        command()
            .args([
                "fetch",
                "cash",
                "--uuid",
                "local:demo",
                "--date",
                "2026-08",
                "--vault-file",
                vault.to_str().unwrap(),
                "--passphrase-env",
                PASSPHRASE_ENV
            ])
            .env(PASSPHRASE_ENV, PASSPHRASE)
            .env("IBKR_FLEX_BASE_URL", &service.base_url)
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(
        fs::read_to_string(
            root.join("demo/flex/cash/2026/flex.100000001.Cash.20260801.20260831.csv")
        )
        .unwrap(),
        cash_csv()
    );
    assert_eq!(service.finish().len(), 2);
    fs::remove_dir_all(directory).unwrap();
}
#[test]
fn binary_inventories_months_per_workspace_and_reports_excluded_files() {
    let directory = temporary_directory();
    let configuration = directory.join("configuration-ib.yaml");
    let vault = directory.join("vault.secrets");
    let root = directory.join("workspace");
    fs::create_dir_all(root.join("perso/flex/cash/2026")).unwrap();
    fs::write(&configuration,format!("schema_version: 1.0.1\nworkspaces:\n  local:\n    path: {}\n    portfolios:\n      - alias: perso\n        portfolio_type: live\n        flex_queries:\n          cash: 100000001\n",root.display())).unwrap();
    assert!(
        command()
            .args([
                "config",
                "yaml",
                "import",
                configuration.to_str().unwrap(),
                "--vault-file",
                vault.to_str().unwrap(),
                "--passphrase-env",
                PASSPHRASE_ENV
            ])
            .env(PASSPHRASE_ENV, PASSPHRASE)
            .status()
            .unwrap()
            .success()
    );
    fs::write(
        root.join("perso/flex/cash/2026/flex.100000001.Cash.20260801.20260831.csv"),
        cash_csv(),
    )
    .unwrap();
    let inventory = command()
        .args([
            "inventory",
            "--vault-file",
            vault.to_str().unwrap(),
            "--passphrase-env",
            PASSPHRASE_ENV,
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .output()
        .unwrap();
    assert!(inventory.status.success());
    assert!(
        String::from_utf8(inventory.stdout)
            .unwrap()
            .contains("AVAILABLE local / perso / cash / 202608")
    );
    fs::remove_dir_all(directory).unwrap();
}
#[test]
fn binary_synchronizes_portfolio_file_workspace_rules_atomically() {
    let directory = temporary_directory();
    let configuration = directory.join("configuration-ib.yaml");
    let vault = directory.join("vault.secrets");
    let root = directory.join("workspace");
    fs::create_dir_all(&root).unwrap();
    fs::write(&configuration,format!("schema_version: 1.0.1\nworkspaces:\n  local:\n    path: {}\n    portfolios:\n      - alias: perso\n        portfolio_type: live\n        flex_queries:\n          cash: 100000001\n",root.display())).unwrap();
    assert!(
        command()
            .args([
                "config",
                "yaml",
                "import",
                configuration.to_str().unwrap(),
                "--vault-file",
                vault.to_str().unwrap(),
                "--passphrase-env",
                PASSPHRASE_ENV
            ])
            .env(PASSPHRASE_ENV, PASSPHRASE)
            .status()
            .unwrap()
            .success()
    );
    let listed = command()
        .args([
            "list",
            "flex",
            "--vault-file",
            vault.to_str().unwrap(),
            "--passphrase-env",
            PASSPHRASE_ENV,
        ])
        .env(PASSPHRASE_ENV, PASSPHRASE)
        .output()
        .unwrap();
    let stdout = String::from_utf8(listed.stdout).unwrap();
    assert!(stdout.contains("local"));
    assert!(stdout.contains(&root.display().to_string()));
    fs::remove_dir_all(directory).unwrap();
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
  "version_number": "1",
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
            .starts_with("Error: CSV header does not match any known schema version:")
    );

    fs::remove_dir_all(&directory).expect("remove temporary directory");
}
