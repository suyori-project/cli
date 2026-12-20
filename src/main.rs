#![forbid(unsafe_code)]

use std::process::ExitCode;

use clap::Parser as _;
use suyori_cli::{Cli, run};

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    // A stalled peer must not keep a transfer open indefinitely. Never retry
    // an owner operation when delivery is uncertain.
    let result = tokio::time::timeout(std::time::Duration::from_secs(150), run(cli)).await;
    let Ok(result) = result else {
        eprintln!("error: deadline exceeded. Check server state before repeating a write.");
        return ExitCode::FAILURE;
    };
    match result {
        Ok(output) => {
            println!("{output}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
