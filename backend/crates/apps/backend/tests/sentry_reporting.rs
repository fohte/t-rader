use std::error::Error;
use std::process::Output;
use std::time::Duration;

use rstest::rstest;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tracing_subscriber::prelude::*;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const CHILD_MODE_ENV: &str = "T_RADER_SENTRY_TEST_MODE";
const TEST_ENVIRONMENT: &str = "synthetic-test";
const MALFORMED_DATABASE_URL: &str =
    "postgres://synthetic-user:synthetic-password/segment@127.0.0.1:5432/synthetic-database";
const REDACTED_DATABASE_ERROR: &str =
    "internal error: Connection Error: The connection string '[REDACTED]' cannot be parsed.";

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
        "tls" => {
            tracing::error!(error = "synthetic failure", "synthetic operation failed");
        }
        "panic" => std::panic::panic_any("synthetic panic"),
        _ => return Err(format!("unknown child mode: {mode}").into()),
    }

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
        .env("RUST_LOG", "info,sqlx=warn")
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
async fn does_not_send_main_error_when_log_filter_disables_it()
-> Result<(), Box<dyn Error + Send + Sync>> {
    let server = fake_sentry_server().await;
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_backend"))
        .arg("--run-job")
        .arg("synthetic-unknown-job")
        .env("RUST_LOG", "off")
        .env("SENTRY_DSN", fake_dsn(&server))
        .env("SENTRY_ENVIRONMENT", TEST_ENVIRONMENT)
        .env_remove("SENTRY_RELEASE")
        .env_remove("DATABASE_URL")
        .output()
        .await?;
    let requests = server.received_requests().await.unwrap_or_default();
    let actual = (
        output.status.code(),
        error_log_lines(&output.stdout)?,
        request_paths(&requests)?,
        events(&requests)?,
    );
    let expected = (Some(1), vec![], vec![], vec![]);

    assert_eq!(actual, expected);
    Ok(())
}

#[rstest]
#[case::migration(
    &["--migrate-only"],
    "internal error: Execution Error: error returned from database: no schema has been selected to create in at line <line>",
)]
#[case::run_job(
    &["--run-job", "us_stock_bars_ingest", "--skip-migration"],
    r#"configuration error: scheduled job 'us_stock_bars_ingest' failed: failed to recover interrupted ingest runs: Execution Error: error returned from database: relation "ingest_run" does not exist at line <line>"#,
)]
#[tokio::test]
async fn sends_database_failure_to_local_sentry_server(
    #[case] args: &[&str],
    #[case] expected_error: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let Some(database_url) = test_database_url() else {
        return Ok(());
    };

    let server = fake_sentry_server().await;
    let output = run_backend(
        args,
        &database_url_with_missing_search_path(&database_url),
        &fake_dsn(&server),
    )
    .await?;
    let requests = server.received_requests().await.unwrap_or_default();
    let actual = (
        output.status.code(),
        normalized_error_log_lines(&output.stdout)?,
        request_paths(&requests)?,
        events(&requests)?,
    );
    let expected = (
        Some(1),
        vec![format!(
            "ERROR backend: backend exited with an error error={expected_error}"
        )],
        vec!["/api/1/envelope/".to_owned()],
        vec![expected_error_event(
            &format!("backend exited with an error: {expected_error}"),
            expected_error,
            "backend",
        )],
    );

    assert_eq!(actual, expected);
    Ok(())
}

#[tokio::test]
async fn redacts_database_url_from_main_failure() -> Result<(), Box<dyn Error + Send + Sync>> {
    let server = fake_sentry_server().await;
    let output = run_backend(
        &["--migrate-only"],
        MALFORMED_DATABASE_URL,
        &fake_dsn(&server),
    )
    .await?;
    let requests = server.received_requests().await.unwrap_or_default();
    let actual = (
        output.status.code(),
        error_log_lines(&output.stdout)?,
        String::from_utf8(output.stderr)?,
        request_paths(&requests)?,
        events(&requests)?,
    );
    let expected = (
        Some(1),
        vec![format!(
            "ERROR backend: backend exited with an error error={REDACTED_DATABASE_ERROR}"
        )],
        "Error: Internal(\"Connection Error: The connection string '[REDACTED]' cannot be parsed.\")\n".to_owned(),
        vec!["/api/1/envelope/".to_owned()],
        vec![expected_error_event(
            &format!("backend exited with an error: {REDACTED_DATABASE_ERROR}"),
            REDACTED_DATABASE_ERROR,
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
    let tls_prefix = tokio::time::timeout(Duration::from_secs(10), server).await???;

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

async fn run_backend(
    args: &[&str],
    database_url: &str,
    dsn: &str,
) -> Result<Output, Box<dyn Error + Send + Sync>> {
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_backend"));
    command
        .args(args)
        .env("DATABASE_URL", database_url)
        .env("RUST_LOG", "info,sqlx=warn")
        .env("SENTRY_DSN", dsn)
        .env("SENTRY_ENVIRONMENT", TEST_ENVIRONMENT)
        .env_remove("SENTRY_RELEASE");

    if args.contains(&"--run-job") {
        command
            .env("DATA_PROVIDER", "none")
            .env("REDIS_URL", "redis://127.0.0.1:1/")
            .env("TRADER_AGENT_API_URL", "disabled");
        for key in [
            "ALPACA_API_KEY_ID",
            "ALPACA_API_SECRET_KEY",
            "FRED_API_KEY",
            "JQUANTS_API_KEY",
            "JQUANTS_PLAN",
            "SEC_USER_AGENT",
        ] {
            command.env_remove(key);
        }
    }

    Ok(command.output().await?)
}

fn test_database_url() -> Option<String> {
    std::env::var("TEST_DATABASE_URL")
        .ok()
        .filter(|url| !url.contains(":0/"))
        .or_else(|| {
            let database_url = std::env::var("DATABASE_URL").ok()?;
            let database_name = database_url.rsplit('/').next()?.split('?').next()?;
            database_name.ends_with("_test").then_some(database_url)
        })
}

fn database_url_with_missing_search_path(database_url: &str) -> String {
    let separator = if database_url.contains('?') { '&' } else { '?' };
    format!("{database_url}{separator}options=-c%20search_path%3Dsynthetic_missing_schema")
}

fn error_log_lines(stdout: &[u8]) -> Result<Vec<String>, Box<dyn Error + Send + Sync>> {
    Ok(std::str::from_utf8(stdout)?
        .lines()
        .filter_map(|line| {
            line.find(" ERROR ")
                .map(|index| line[index + 1..].to_owned())
        })
        .collect())
}

fn normalized_error_log_lines(stdout: &[u8]) -> Result<Vec<String>, Box<dyn Error + Send + Sync>> {
    Ok(error_log_lines(stdout)?
        .into_iter()
        .map(|line| normalize_postgres_error_location(&line))
        .collect())
}

fn normalize_postgres_error_location(message: &str) -> String {
    const MARKER: &str = " at line ";

    let Some(marker_start) = message.rfind(MARKER) else {
        return message.to_owned();
    };
    let digits_start = marker_start + MARKER.len();
    let digits_len = message[digits_start..]
        .bytes()
        .take_while(u8::is_ascii_digit)
        .count();
    if digits_len == 0 {
        return message.to_owned();
    }

    format!(
        "{}<line>{}",
        &message[..digits_start],
        &message[digits_start + digits_len..]
    )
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
            Value::String(string) => {
                *string = normalize_postgres_error_location(string);
            }
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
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
