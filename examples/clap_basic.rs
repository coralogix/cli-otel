// Copyright 2026 Coralogix Ltd.
// SPDX-License-Identifier: Apache-2.0

use clap::Command;
use cli_otel::{run, Config, RunError};

#[tokio::main]
async fn main() {
    let command = Command::new("example-cli").subcommand(Command::new("status"));
    let config = Config::from_env("example-cli")
        .with_service_version(env!("CARGO_PKG_VERSION"))
        .with_telemetry_enabled(true);
    let result = run(command, config, |matches| async move {
        let _ = matches;
        Ok::<i32, std::io::Error>(0)
    })
    .await;

    match result {
        Ok(code) => std::process::exit(code),
        Err(RunError::Parse(error)) => error.exit(),
        Err(RunError::Dispatch(_)) => std::process::exit(1),
    }
}
