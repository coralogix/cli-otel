// Copyright 2026 Coralogix Ltd.
// SPDX-License-Identifier: Apache-2.0

#![cfg(feature = "clap")]

use clap::{Arg, Command};
use cli_otel::{run, run_with_classifier, Config, Endpoint, KeyValue, Outcome, RunError};
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::any_value::Value;
use opentelemetry_proto::tonic::trace::v1::Span;
use prost::Message;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command as ProcessCommand;
use std::time::Duration;

const ENDPOINT_ENV: &str = "CLI_OTEL_TEST_RUN_ENDPOINT";

#[tokio::test]
async fn run_entry_child() {
    let Ok(url) = std::env::var(ENDPOINT_ENV) else {
        return;
    };
    let config = Config::from_env("test-cli")
        .with_endpoint(Endpoint::new(url.parse().unwrap()))
        .with_telemetry_enabled(true);
    let result = run(
        Command::new("test-cli").subcommand(Command::new("run_entry_child")),
        config,
        |_| async { Ok::<(), std::io::Error>(()) },
    )
    .await;
    assert!(matches!(result, Err(RunError::Parse(_))));
}

/// Runs on a current-thread runtime: a task spawned while dispatch is suspended runs on the
/// same thread, so it sees any command context left attached to that thread.
#[tokio::test]
async fn run_context_child() {
    let Ok(url) = std::env::var(ENDPOINT_ENV) else {
        return;
    };
    let config = Config::from_env("test-cli")
        .with_endpoint(Endpoint::new(url.parse().unwrap()))
        .with_telemetry_enabled(true)
        .with_bounded_command_attribute("test.classifier", &["recorded"])
        .with_bounded_command_attribute("test.leak", &["recorded"]);
    // Accept the test harness arguments so parsing succeeds.
    let command = Command::new("test-cli").arg(
        Arg::new("harness")
            .num_args(0..)
            .trailing_var_arg(true)
            .allow_hyphen_values(true),
    );
    let result = run_with_classifier(
        command,
        config,
        |_| async {
            tokio::spawn(async {
                cli_otel::record_attribute(KeyValue::new("test.leak", "recorded"));
            })
            .await
            .unwrap();
            Ok::<(), std::io::Error>(())
        },
        |_| {
            cli_otel::record_attribute(KeyValue::new("test.classifier", "recorded"));
            Outcome::completed(0)
        },
    )
    .await;
    assert!(result.is_ok());
}

/// Runs the named child test against a one-request collector and returns its span.
fn span_from_child(child_test: &str) -> Span {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let (mut stream, _) = loop {
            match listener.accept() {
                Ok(connection) => break connection,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "collector received no request"
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("collector accept failed: {error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut data = Vec::new();
        let (start, length) = loop {
            let mut chunk = [0; 4096];
            let read = stream.read(&mut chunk).unwrap();
            assert!(read > 0);
            data.extend_from_slice(&chunk[..read]);
            if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                let start = pos + 4;
                let length = String::from_utf8_lossy(&data[..pos])
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse::<usize>().ok())
                    })
                    .unwrap();
                break (start, length);
            }
        };
        while data.len() < start + length {
            let mut chunk = [0; 4096];
            let read = stream.read(&mut chunk).unwrap();
            assert!(read > 0);
            data.extend_from_slice(&chunk[..read]);
        }
        stream
            .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")
            .unwrap();
        data[start..start + length].to_vec()
    });
    let mut child = ProcessCommand::new(std::env::current_exe().unwrap());
    child
        .env_clear()
        .args([child_test, "--exact", "--nocapture"])
        .env(ENDPOINT_ENV, format!("http://{address}/v1/traces"));
    #[cfg(windows)]
    if let Some(system_root) = std::env::var_os("SystemRoot") {
        child.env("SystemRoot", system_root);
    }
    let output = child.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let request = ExportTraceServiceRequest::decode(server.join().unwrap().as_slice()).unwrap();
    request.resource_spans[0].scope_spans[0].spans[0].clone()
}

fn has_string(span: &Span, key: &str, expected: &str) -> bool {
    span.attributes.iter().any(|kv| {
        kv.key == key
            && matches!(kv.value.as_ref().and_then(|v| v.value.as_ref()), Some(Value::StringValue(value)) if value == expected)
    })
}

#[test]
fn run_entry_preserves_command_on_parse_error() {
    let span = span_from_child("run_entry_child");
    assert_eq!(span.name, "test-cli run_entry_child");
    assert!(has_string(&span, "cli.command", "run_entry_child"));
    assert!(has_string(&span, "error.type", "argument_parse"));
}

#[test]
fn run_keeps_context_for_classifier_and_off_suspended_threads() {
    let span = span_from_child("run_context_child");
    assert!(has_string(&span, "test.classifier", "recorded"));
    assert!(!span.attributes.iter().any(|kv| kv.key == "test.leak"));
}
