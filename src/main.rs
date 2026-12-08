use std::env;

#[tokio::main]
async fn main() {
    if let Err(error) = ibkr_flex_cli::run(env::args().skip(1).collect()).await {
        eprintln!("Error: {error}");
        std::process::exit(1);
    }
}
