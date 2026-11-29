//! `vjump-manager`: `serve` runs the server, the other commands are thin clients of the
//! loopback control port.

use std::process::ExitCode;

use clap::Parser;
use server::{cli::Cli, client, serve};

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command.client_call() {
        None => serve::run().await,
        Some(call) => client::run(call).await,
    }
}
