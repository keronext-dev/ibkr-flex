use std::{
    fs,
    process::Command,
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

#[test]
fn binary_exposes_help_version_and_a_secret_safe_configuration_workflow() {
    let directory = temporary_directory();
    let configuration = directory.join("configuration é.csv");
    let vault = directory.join("vault é.secrets");
    let exported = directory.join("export é.csv");
    let header = "schema_version,uuid,ibkr_login,environment,ibkr_account_id,portfolio_name,flex_token,flex_query_cash_id,flex_query_dividends_accruals_id,flex_query_interest_accruals_id,flex_query_lent_id,flex_query_nav_base_id,flex_query_options_paid_id,flex_query_pnl_id,flex_query_st_of_funds_id,flex_query_trades_id";
    let row = format!(
        "1,550e8400-e29b-41d4-a716-446655440000,alice,production,U1234567,Portefeuille démo,{FLEX_TOKEN},100000001,,,,,,,,100000009"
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
            .contains("Usage: ibkr-flex-cli")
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
    assert!(listed_stdout.contains("Token Flex : présent"));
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
