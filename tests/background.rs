// Copyright 2026 Coralogix Ltd.
// SPDX-License-Identifier: Apache-2.0

#![cfg(all(feature = "background-export", feature = "clap"))]

use clap::{Arg, Command};
use cli_otel::{CommandSession, Config, Endpoint, Outcome};
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use prost::Message;
use std::sync::Arc;

fn config() -> Config {
    Config::from_env("test-cli")
        .with_endpoint(Endpoint::new(
            "http://127.0.0.1:12345/v1/traces".parse().unwrap(),
        ))
        .with_telemetry_enabled(true)
}

#[tokio::test]
async fn background_payload_contains_only_filtered_telemetry() {
    let mut endpoint = Endpoint::new("https://owned.example/v1/traces".parse().unwrap());
    endpoint.headers.insert(
        "authorization",
        "Bearer private-key-sentinel".parse().unwrap(),
    );
    let session = CommandSession::start(config().with_endpoint(endpoint));
    session
        .parse_from(
            Command::new("test-cli")
                .subcommand(Command::new("query").arg(Arg::new("value").long("value"))),
            ["test-cli", "query", "--value", "private-sentinel"],
        )
        .unwrap();
    session
        .in_context(async {
            cli_otel::record_attribute(cli_otel::KeyValue::new(
                "private.attribute",
                "private-sentinel",
            ));
        })
        .await;
    let bytes = session
        .prepare_background(Outcome::completed(1))
        .await
        .unwrap();
    let payload = ExportTraceServiceRequest::decode(bytes.as_slice()).unwrap();
    assert!(!format!("{payload:?}").contains("private-sentinel"));
    assert!(!format!("{payload:?}").contains("private-key-sentinel"));
    assert_eq!(
        payload.resource_spans[0].scope_spans[0].spans[0].name,
        "test-cli query --value"
    );
}

#[tokio::test]
async fn background_rejects_nontransferable_consent_callbacks() {
    let config = config().with_consent_callback(Arc::new(|_| true));
    let session = CommandSession::start(config);
    assert!(session
        .prepare_background(Outcome::completed(0))
        .await
        .is_none());
}

#[tokio::test]
async fn background_export_never_follows_collector_redirects() {
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let initial = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_address = target.local_addr().unwrap();
    let initial_address = initial.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = initial.accept().await.unwrap();
        let mut request = [0; 4096];
        let _ = stream.read(&mut request).await.unwrap();
        stream.write_all(format!("HTTP/1.1 302 Found\r\nLocation: http://{target_address}/v1/traces\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
    });
    let endpoint: reqwest::Url = format!("http://{initial_address}/v1/traces")
        .parse()
        .unwrap();
    let config = Config::from_env("test-cli")
        .with_endpoint(Endpoint::new(endpoint))
        .with_telemetry_enabled(true);
    let session = CommandSession::start(config.clone());
    let payload = session
        .prepare_background(Outcome::completed(0))
        .await
        .unwrap();
    cli_otel::export_background(config, &payload).await;
    server.await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), target.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn help_exits_are_distinguishable_without_exporting_input_values() {
    use opentelemetry_proto::tonic::common::v1::any_value::Value;
    for (args, help) in [
        (vec!["test-cli", "logs", "--help"], true),
        (vec!["test-cli", "logs", "-h"], true),
        (vec!["test-cli", "help", "logs"], true),
        (
            vec!["test-cli", "--profile=--help", "logs", "--private-sentinel"],
            false,
        ),
        (vec!["test-cli", "--version"], false),
        (vec!["test-cli", "logs", "--private-sentinel"], false),
        (vec!["test-cli", "--profile", "--help"], false),
    ] {
        let session = CommandSession::start(config());
        let command = Command::new("test-cli")
            .version("1")
            .arg(Arg::new("profile").long("profile"))
            .subcommand(Command::new("logs"));
        let error = session.parse_from(command, args).unwrap_err();
        let bytes = session
            .prepare_background(Outcome::from_parse_error(&error))
            .await
            .unwrap();
        let payload = ExportTraceServiceRequest::decode(bytes.as_slice()).unwrap();
        let span = &payload.resource_spans[0].scope_spans[0].spans[0];
        let flags = span
            .attributes
            .iter()
            .find(|kv| kv.key == "cli.flags")
            .and_then(|kv| kv.value.as_ref())
            .and_then(|value| value.value.as_ref());
        let marked = matches!(flags, Some(Value::ArrayValue(array)) if array.values.iter().any(|value| matches!(&value.value, Some(Value::StringValue(value)) if value == "--help")));
        assert_eq!(marked, help, "error kind: {:?}", error.kind());
        assert!(!format!("{payload:?}").contains("private-sentinel"));
    }
}
