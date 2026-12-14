// Copyright 2026 Coralogix Ltd.
// SPDX-License-Identifier: Apache-2.0

//! Regression tests: application attributes cannot replace library fields, and
//! flags do not count toward the failure-log command depth.

use clap::{Arg, ArgAction, Command};
use cli_otel::{CommandSession, Config, Endpoint, Outcome, TransportCompression};
use opentelemetry_proto::tonic::collector::logs::v1::ExportLogsServiceRequest;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::any_value::Value;
use prost::Message;
use reqwest::Url;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Accepts requests until the client goes quiet; returns `(path, body)` pairs.
async fn collect(listener: TcpListener) -> Vec<(String, Vec<u8>)> {
    let mut requests = Vec::new();
    while let Ok(Ok((mut stream, _))) =
        tokio::time::timeout(Duration::from_secs(2), listener.accept()).await
    {
        let mut data = Vec::new();
        let mut chunk = [0_u8; 16 * 1024];
        loop {
            let read = stream.read(&mut chunk).await.expect("read");
            if read == 0 {
                break;
            }
            data.extend_from_slice(&chunk[..read]);
            let Some(split) = data.windows(4).position(|w| w == b"\r\n\r\n") else {
                continue;
            };
            let headers = String::from_utf8_lossy(&data[..split]).to_string();
            let length: usize = headers
                .lines()
                .find_map(|line| {
                    let lower = line.to_ascii_lowercase();
                    lower
                        .strip_prefix("content-length: ")
                        .and_then(|value| value.trim().parse().ok())
                })
                .unwrap_or(0);
            let start = split + 4;
            if data.len() >= start + length {
                let path = headers.split(' ').nth(1).unwrap_or_default().to_owned();
                requests.push((path, data[start..start + length].to_vec()));
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")
                    .await
                    .expect("write response");
                break;
            }
        }
    }
    requests
}

/// Runs one failed command (exit 1) and returns every exit-code value on the span
/// and the number of failure logs received.
async fn failed_command(args: &[&str], recorded_exit_code: Option<i64>) -> (Vec<i64>, usize) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("addr");
    let server = tokio::spawn(collect(listener));
    let mut endpoint = Endpoint::new(Url::parse(&format!("http://{address}/v1/traces")).unwrap());
    endpoint.compression = TransportCompression::None;
    let config = Config::from_env("test-cli")
        .with_endpoint(endpoint)
        .with_telemetry_enabled(true)
        .with_command_failure_logs(true);
    let mut command = Command::new("test-cli").subcommand(Command::new("sub"));
    for flag in ["a", "b", "c", "d", "e", "f", "g", "h"] {
        command = command.arg(
            Arg::new(flag)
                .long(flag)
                .global(true)
                .action(ArgAction::SetTrue),
        );
    }

    let session = CommandSession::start(config);
    session.parse_from(command, args).expect("parse");
    session
        .in_context(async {
            if let Some(code) = recorded_exit_code {
                cli_otel::record_attribute(cli_otel::KeyValue::new(
                    cli_otel::PROCESS_EXIT_CODE,
                    code,
                ));
            }
        })
        .await;
    session.finish(Outcome::completed(1)).await;

    let mut exit_codes = Vec::new();
    let mut failure_logs = 0;
    for (path, body) in server.await.expect("server") {
        if path.ends_with("/v1/traces") {
            let request = ExportTraceServiceRequest::decode(body.as_slice()).expect("traces");
            let span = &request.resource_spans[0].scope_spans[0].spans[0];
            exit_codes = span
                .attributes
                .iter()
                .filter(|attribute| attribute.key == cli_otel::PROCESS_EXIT_CODE)
                .filter_map(|attribute| match attribute.value.as_ref()?.value {
                    Some(Value::IntValue(code)) => Some(code),
                    _ => None,
                })
                .collect();
        } else if path.ends_with("/v1/logs") {
            let request = ExportLogsServiceRequest::decode(body.as_slice()).expect("logs");
            failure_logs += request
                .resource_logs
                .iter()
                .flat_map(|logs| &logs.scope_logs)
                .map(|scope| scope.log_records.len())
                .sum::<usize>();
        }
    }
    (exit_codes, failure_logs)
}

#[tokio::test]
async fn application_cannot_replace_exit_code() {
    let (exit_codes, failure_logs) = failed_command(&["test-cli", "sub", "--a"], Some(0)).await;
    assert_eq!(exit_codes, vec![1]);
    assert_eq!(failure_logs, 1);
}

#[tokio::test]
async fn flags_do_not_count_toward_failure_log_depth() {
    let args = [
        "test-cli", "sub", "--a", "--b", "--c", "--d", "--e", "--f", "--g", "--h",
    ];
    let (exit_codes, failure_logs) = failed_command(&args, None).await;
    assert_eq!(exit_codes, vec![1]);
    assert_eq!(failure_logs, 1);
}
