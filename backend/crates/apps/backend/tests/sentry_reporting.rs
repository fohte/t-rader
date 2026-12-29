use std::error::Error;
use std::process::Output;

use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tracing_subscriber::prelude::*;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const CHILD_MODE_ENV: &str = "T_RADER_SENTRY_TEST_MODE";
const TEST_ENVIRONMENT: &str = "synthetic-test";

#[test]
fn sentry_child_entrypoint() -> Result<(), Box<dyn Error + Send + Sync>> {
    let Ok(mode) = std::env::var(CHILD_MODE_ENV) else {
        return Ok(());
    };

    let _sentry_guard = fohte_service_kit::sentry::init_from_env()?;
    tracing_subscriber::registry()
        .with(fohte_service_kit::sentry::layer())
        .try_init()?;

    match mode.as_str() {
        "error" | "tls" => {
            tracing::error!(error = "synthetic failure", "synthetic operation failed");
        }
        "panic" => std::panic::panic_any("synthetic panic"),
        _ => return Err(format!("unknown child mode: {mode}").into()),
    }

    Ok(())
}

#[tokio::test]
async fn sends_tracing_error_to_local_sentry_server() -> Result<(), Box<dyn Error + Send + Sync>> {
    let server = fake_sentry_server().await;
    let output = run_child("error", &fake_dsn(&server)).await?;
    let requests = server
        .received_requests()
        .await
        .ok_or_else(|| std::io::Error::other("no Sentry request was recorded"))?;
    let actual = (
        output.status.code(),
        request_paths(&requests)?,
        events(&requests)?,
    );
    let expected = (
        Some(0),
        vec!["/api/1/envelope/".to_owned()],
        vec![expected_error_event(
            "synthetic operation failed: synthetic failure",
            "synthetic failure",
            module_path!(),
        )],
    );

    assert_eq!(actual, expected);
    Ok(())
}

#[tokio::test]
async fn sends_panic_to_local_sentry_server() -> Result<(), Box<dyn Error + Send + Sync>> {
    let server = fake_sentry_server().await;
    let output = run_child("panic", &fake_dsn(&server)).await?;
    let requests = server
        .received_requests()
        .await
        .ok_or_else(|| std::io::Error::other("no Sentry request was recorded"))?;
    let actual = (
        output.status.success(),
        request_paths(&requests)?,
        events(&requests)?,
    );
    let expected = (
        false,
        vec!["/api/1/envelope/".to_owned()],
        vec![expected_panic_event()],
    );

    assert_eq!(actual, expected);
    Ok(())
}

#[tokio::test]
async fn sends_main_failure_to_local_sentry_server() -> Result<(), Box<dyn Error + Send + Sync>> {
    let server = fake_sentry_server().await;
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_backend"))
        .arg("--run-job")
        .arg("synthetic-unknown-job")
        .env("SENTRY_DSN", fake_dsn(&server))
        .env("SENTRY_ENVIRONMENT", TEST_ENVIRONMENT)
        .env_remove("SENTRY_RELEASE")
        .env_remove("DATABASE_URL")
        .output()
        .await?;
    let requests = server
        .received_requests()
        .await
        .ok_or_else(|| std::io::Error::other("no Sentry request was recorded"))?;
    let actual = (
        output.status.code(),
        request_paths(&requests)?,
        events(&requests)?,
    );
    let expected = (
        Some(1),
        vec!["/api/1/envelope/".to_owned()],
        vec![expected_error_event(
            "backend exited with an error: configuration error: unknown job: synthetic-unknown-job",
            "configuration error: unknown job: synthetic-unknown-job",
            "backend",
        )],
    );

    assert_eq!(actual, expected);
    Ok(())
}

#[tokio::test]
async fn creates_sentry_tls_client_with_backend_crypto_features()
-> Result<(), Box<dyn Error + Send + Sync>> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await?;
        let mut prefix = [0; 2];
        stream.read_exact(&mut prefix).await?;
        Ok::<_, std::io::Error>(prefix)
    });
    let dsn = format!("https://public@{address}/1");
    let output = run_child("tls", &dsn).await?;
    let tls_prefix = server.await??;

    assert_eq!((output.status.success(), tls_prefix), (true, [0x16, 0x03]));
    Ok(())
}

#[tokio::test]
async fn dump_openapi_remains_json_only_without_sentry_configuration()
-> Result<(), Box<dyn Error + Send + Sync>> {
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_backend"))
        .arg("--dump-openapi")
        .env_remove("SENTRY_DSN")
        .env_remove("SENTRY_ENVIRONMENT")
        .env_remove("SENTRY_RELEASE")
        .output()
        .await?;
    let stdout_json = serde_json::from_slice::<Value>(&output.stdout)
        .map(|document| document.is_object())
        .map_err(|error| error.to_string());

    assert_eq!(
        (
            output.status.success(),
            output.stderr.is_empty(),
            stdout_json
        ),
        (true, true, Ok(true)),
    );
    Ok(())
}

#[test]
fn builds_tls_client_with_backend_crypto_features() {
    let result = reqwest::Client::builder()
        .build()
        .map(|_| ())
        .map_err(|error| error.to_string());

    assert_eq!(result, Ok(()));
}

async fn fake_sentry_server() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    server
}

fn fake_dsn(server: &MockServer) -> String {
    server.uri().replacen("http://", "http://public@", 1) + "/1"
}

async fn run_child(mode: &str, dsn: &str) -> Result<Output, Box<dyn Error + Send + Sync>> {
    Ok(tokio::process::Command::new(std::env::current_exe()?)
        .arg("--exact")
        .arg("sentry_child_entrypoint")
        .arg("--nocapture")
        .env(CHILD_MODE_ENV, mode)
        .env("SENTRY_DSN", dsn)
        .env("SENTRY_ENVIRONMENT", TEST_ENVIRONMENT)
        .env_remove("SENTRY_RELEASE")
        .output()
        .await?)
}

fn request_paths(requests: &[Request]) -> Result<Vec<String>, Box<dyn Error + Send + Sync>> {
    Ok(requests
        .iter()
        .map(|request| request.url.path().to_owned())
        .collect())
}

fn events(requests: &[Request]) -> Result<Vec<Value>, Box<dyn Error + Send + Sync>> {
    requests
        .iter()
        .map(|request| {
            let body = std::str::from_utf8(&request.body)?;
            let event_json = body.lines().last().ok_or("Sentry envelope has no event")?;
            let mut event = serde_json::from_str(event_json)?;
            normalize_json(&mut event, None);
            Ok(event)
        })
        .collect()
}

fn normalize_json(value: &mut Value, key: Option<&str>) {
    match key {
        Some("event_id") => *value = json!("<event-id>"),
        Some("timestamp") => *value = json!("<timestamp>"),
        Some("file") => *value = json!("<file>"),
        Some("line") => *value = json!("<line>"),
        Some("trace_id" | "span_id" | "parent_span_id") => *value = json!("<trace-id>"),
        Some("stacktrace") => *value = json!("<stacktrace>"),
        _ => match value {
            Value::Array(values) => {
                for value in values {
                    normalize_json(value, key);
                }
            }
            Value::Object(values) => {
                for (key, value) in values {
                    normalize_json(value, Some(key));
                }
            }
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
        },
    }
}

fn expected_error_event(message: &str, error: &str, module: &str) -> Value {
    json!({
        "contexts": {
            "Rust Tracing Fields": {
                "error": error,
                "type": "unknown",
            },
            "Rust Tracing Location": {
                "file": "<file>",
                "line": "<line>",
                "module_path": module,
                "type": "unknown",
            },
            "trace": {
                "span_id": "<trace-id>",
                "trace_id": "<trace-id>",
                "type": "trace",
            },
        },
        "environment": TEST_ENVIRONMENT,
        "event_id": "<event-id>",
        "logger": module,
        "message": message,
        "platform": "native",
        "sdk": {
            "integrations": ["panic"],
            "name": "sentry.rust",
            "packages": [{
                "name": "cargo:sentry",
                "version": "0.49.6",
            }],
            "version": "0.49.6",
        },
        "timestamp": "<timestamp>",
    })
}

fn expected_panic_event() -> Value {
    json!({
        "contexts": {
            "trace": {
                "span_id": "<trace-id>",
                "trace_id": "<trace-id>",
                "type": "trace",
            },
        },
        "environment": TEST_ENVIRONMENT,
        "event_id": "<event-id>",
        "exception": {
            "values": [{
                "mechanism": {
                    "handled": false,
                    "type": "panic",
                },
                "stacktrace": "<stacktrace>",
                "type": "panic",
                "value": "synthetic panic",
            }],
        },
        "level": "fatal",
        "platform": "native",
        "sdk": {
            "integrations": ["panic"],
            "name": "sentry.rust",
            "packages": [{
                "name": "cargo:sentry",
                "version": "0.49.6",
            }],
            "version": "0.49.6",
        },
        "timestamp": "<timestamp>",
    })
}
