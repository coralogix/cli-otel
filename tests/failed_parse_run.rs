// Copyright 2026 Coralogix Ltd.
// SPDX-License-Identifier: Apache-2.0

#![cfg(feature = "clap")]

use clap::Command;
use cli_otel::{run, Config, Endpoint, RunError};
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::any_value::Value;
use prost::Message;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command as ProcessCommand;
use std::time::Duration;

#[tokio::test]
async fn run_entry_child() {
    let Ok(url) = std::env::var("CLI_OTEL_TEST_RUN_ENDPOINT") else {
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

#[test]
fn run_entry_preserves_command_on_parse_error() {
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
        .args(["run_entry_child", "--exact", "--nocapture"])
        .env(
            "CLI_OTEL_TEST_RUN_ENDPOINT",
            format!("http://{address}/v1/traces"),
        );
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
    let span = &request.resource_spans[0].scope_spans[0].spans[0];
    assert_eq!(span.name, "test-cli run_entry_child");
    assert!(span.attributes.iter().any(|kv| kv.key == "cli.command" && matches!(kv.value.as_ref().and_then(|v| v.value.as_ref()), Some(Value::StringValue(value)) if value == "run_entry_child")));
    assert!(span.attributes.iter().any(|kv| kv.key == "error.type" && matches!(kv.value.as_ref().and_then(|v| v.value.as_ref()), Some(Value::StringValue(value)) if value == "argument_parse")));
}
