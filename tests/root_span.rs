// Copyright 2026 Coralogix Ltd.
// SPDX-License-Identifier: Apache-2.0

use clap::{Arg, Command};
use cli_otel::{CommandSession, Config, Endpoint, Outcome, TransportCompression};
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use prost::Message;
use reqwest::Url;
use std::io::ErrorKind;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[tokio::test]
async fn command_span_is_root_despite_inherited_trace_context() {
    std::env::set_var(
        "TRACEPARENT",
        "00-64daa49b6edd4fdf5c29b2490cd5a75a-8de89fcb53607b2b-01",
    );
    std::env::set_var("TRACESTATE", "vendor=value");
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("addr");
    let endpoint = Url::parse(&format!("http://{address}/v1/traces")).expect("url");
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let mut data = Vec::new();
        loop {
            let mut chunk = [0_u8; 4096];
            let read = stream.read(&mut chunk).await.expect("read");
            if read == 0 {
                break;
            }
            data.extend_from_slice(&chunk[..read]);
            if data.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        let split = data
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .expect("header split")
            + 4;
        let headers = String::from_utf8_lossy(&data[..split]);
        let length = headers
            .lines()
            .find_map(|line| {
                let lower = line.to_ascii_lowercase();
                lower
                    .strip_prefix("content-length: ")
                    .and_then(|size| size.trim().parse::<usize>().ok())
            })
            .expect("content length");
        let mut body = data[split..].to_vec();
        while body.len() < length {
            let mut chunk = vec![0_u8; length - body.len()];
            match stream.read_exact(&mut chunk).await {
                Ok(_) => body.extend_from_slice(&chunk),
                Err(error) if error.kind() == ErrorKind::UnexpectedEof => break,
                Err(error) => panic!("read body: {error}"),
            }
        }
        stream
            .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")
            .await
            .expect("write response");
        body
    });

    let mut endpoint_config = Endpoint::new(endpoint);
    endpoint_config.compression = TransportCompression::None;
    let config = Config::from_env("test-cli")
        .with_endpoint(endpoint_config)
        .with_telemetry_enabled(true)
        .with_resource_attributes(vec![cli_otel::KeyValue::new("secret.resource", "hidden")])
        .with_allowlist(Arc::new(|_, key, _| !key.starts_with("secret.")));

    use opentelemetry::trace::{
        SpanContext, SpanId, TraceContextExt, TraceFlags, TraceId, TraceState,
    };
    let remote = SpanContext::new(
        TraceId::from_bytes([1; 16]),
        SpanId::from_bytes([2; 8]),
        TraceFlags::SAMPLED,
        true,
        TraceState::default(),
    );
    let guard = opentelemetry::Context::new()
        .with_remote_span_context(remote)
        .attach();
    let session = CommandSession::start(config);
    drop(guard);
    session
        .parse_from(
            Command::new("test-cli")
                .arg(Arg::new("profile").long("profile").short('p'))
                .subcommand(
                    Command::new("logs")
                        .subcommand(Command::new("query").arg(Arg::new("query").long("query"))),
                ),
            [
                "test-cli",
                "-p",
                "private-profile-sentinel",
                "logs",
                "query",
                "--query",
                "private-query-sentinel",
            ],
        )
        .expect("parse");
    session
        .in_context(async {
            cli_otel::record_attribute(cli_otel::KeyValue::new("secret.extension", "hidden"));
            cli_otel::record_attribute(cli_otel::KeyValue::new(
                cli_otel::CLI_AGENT_SESSION_ID,
                "private-raw-session-sentinel",
            ));
            if let Some(mut child) =
                cli_otel::start_child_span("child", cli_otel::SpanKind::Client, || {
                    vec![cli_otel::KeyValue::new("secret.child", "hidden")]
                })
            {
                cli_otel::Span::end(&mut child);
            }
        })
        .await;
    session.finish(Outcome::completed(0)).await;

    let body = server.await.expect("server join");
    let request = ExportTraceServiceRequest::decode(body.as_slice()).expect("decode trace body");
    assert_eq!(request.resource_spans.len(), 1);
    let resource = &request.resource_spans[0];
    assert!(!resource
        .resource
        .as_ref()
        .unwrap()
        .attributes
        .iter()
        .any(|kv| kv.key == "secret.resource"));
    assert!(resource.scope_spans[0].spans.iter().all(|span| span
        .attributes
        .iter()
        .all(|kv| !kv.key.starts_with("secret."))));
    let span = resource.scope_spans[0]
        .spans
        .iter()
        .find(|span| span.name.starts_with("test-cli logs query"))
        .expect("command span");
    assert!(span.parent_span_id.is_empty() || span.parent_span_id.iter().all(|byte| *byte == 0));
    assert_ne!(span.trace_id, hex_trace_id());
    let child = resource.scope_spans[0]
        .spans
        .iter()
        .find(|item| item.name == "child")
        .expect("child span");
    assert_eq!(child.parent_span_id, span.span_id);
    let attribute = |key: &str| {
        span.attributes
            .iter()
            .find(|a| a.key == key)
            .and_then(|a| a.value.as_ref())
            .and_then(|v| v.value.as_ref())
            .expect("attribute")
    };
    use opentelemetry_proto::tonic::common::v1::any_value::Value;
    assert_eq!(
        attribute("cli.command"),
        &Value::StringValue("logs query".into())
    );
    assert_eq!(
        attribute("cli.flags"),
        &Value::ArrayValue(opentelemetry_proto::tonic::common::v1::ArrayValue {
            values: vec![
                opentelemetry_proto::tonic::common::v1::AnyValue {
                    value: Some(Value::StringValue("--profile".into()))
                },
                opentelemetry_proto::tonic::common::v1::AnyValue {
                    value: Some(Value::StringValue("--query".into()))
                },
            ]
        })
    );
    use std::io::IsTerminal;
    assert_eq!(
        attribute("process.interactive"),
        &Value::BoolValue(std::io::stdin().is_terminal())
    );
    assert!(!format!("{request:?}").contains("private-profile-sentinel"));
    assert!(!format!("{request:?}").contains("private-query-sentinel"));
    assert!(!format!("{request:?}").contains("private-raw-session-sentinel"));
}

fn hex_trace_id() -> Vec<u8> {
    vec![
        0x64, 0xda, 0xa4, 0x9b, 0x6e, 0xdd, 0x4f, 0xdf, 0x5c, 0x29, 0xb2, 0x49, 0x0c, 0xd5, 0xa7,
        0x5a,
    ]
}

#[tokio::test]
async fn disabled_session_preserves_current_trace_context() {
    use opentelemetry::trace::{
        FutureExt, SpanContext, SpanId, TraceContextExt, TraceFlags, TraceId, TraceState,
    };
    let span_id = SpanId::from_bytes([7; 8]);
    let parent = SpanContext::new(
        TraceId::from_bytes([1; 16]),
        span_id,
        TraceFlags::SAMPLED,
        true,
        TraceState::default(),
    );
    let context = opentelemetry::Context::new().with_remote_span_context(parent);
    async {
        let session = CommandSession::start(
            Config::from_env("test-cli").with_consent_callback(Arc::new(|_| false)),
        );
        session
            .in_context(async {
                let current = opentelemetry::Context::current();
                assert_eq!(current.span().span_context().span_id(), span_id);
            })
            .await;
    }
    .with_context(context)
    .await;
}
