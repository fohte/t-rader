use std::sync::Arc;

use core_application::daily_bar_source::SharedDailyBarSource;
use gateway_ibkr::{IbkrClient, RATE_LIMIT_KEY_PREFIX};
use gateway_jquants::{JQuantsClient, JQuantsPlan};
use rate_limit::RateLimiter;

use crate::startup::StartupError;

pub(super) struct DailyBarSources {
    pub(super) daily_bar_source: Option<SharedDailyBarSource>,
    pub(super) jquants_ingest_client: Option<Arc<JQuantsClient>>,
}

pub(super) fn build_daily_bar_sources(
    redis_url: &str,
    jquants_config: Option<(String, JQuantsPlan)>,
) -> Result<DailyBarSources, StartupError> {
    let provider_kind = std::env::var("DATA_PROVIDER")
        .ok()
        .map(|value| value.to_lowercase())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "jquants".to_string());

    let (daily_bar_source, jquants_ingest_client) = match provider_kind.as_str() {
        "none" => {
            tracing::info!("DATA_PROVIDER=none: 日足データの取得元を無効化して起動します");
            (None, None)
        }
        "ibkr" => {
            let base_url = std::env::var("IBKR_BASE_URL")
                .ok()
                .filter(|value| !value.is_empty());
            let session_token = std::env::var("IBKR_SESSION_TOKEN")
                .ok()
                .filter(|value| !value.is_empty());
            let exchange = std::env::var("IBKR_EXCHANGE")
                .ok()
                .filter(|value| !value.is_empty());
            let rate_limiter =
                RateLimiter::new(redis_url, RATE_LIMIT_KEY_PREFIX).map_err(|error| {
                    StartupError::Config(format!("failed to initialize IBKR rate limiter: {error}"))
                })?;
            let client = Arc::new(
                IbkrClient::new(
                    base_url,
                    session_token,
                    exchange,
                    rate_limiter,
                    std::time::Duration::from_secs(30),
                )
                .map_err(|error| {
                    StartupError::Config(format!("failed to initialize IBKR client: {error}"))
                })?,
            );
            tracing::info!("IBKR 日足データ取得元を初期化しました");
            let source: SharedDailyBarSource = client;
            (Some(source), None)
        }
        "jquants" => match jquants_config {
            Some((api_key, plan)) => {
                let request_client = Arc::new(
                    JQuantsClient::new(
                        redis_url,
                        api_key.clone(),
                        plan,
                        std::time::Duration::from_secs(30),
                    )
                    .map_err(|error| {
                        StartupError::Config(format!(
                            "failed to initialize J-Quants request client: {error}"
                        ))
                    })?,
                );
                // `Duration::ZERO` は quota 不足時に即時エラーになるため、取り込み側は最大値を渡す。
                let ingest_client = Arc::new(
                    JQuantsClient::new(redis_url, api_key, plan, std::time::Duration::MAX)
                        .map_err(|error| {
                            StartupError::Config(format!(
                                "failed to initialize J-Quants ingest client: {error}"
                            ))
                        })?,
                );
                tracing::info!("J-Quants 日足データ取得元を初期化しました");
                let source: SharedDailyBarSource = request_client.clone();
                (Some(source), Some(ingest_client))
            }
            _ => {
                tracing::warn!("JQUANTS_API_KEY が未設定のため、日足データ取得元なしで起動します");
                (None, None)
            }
        },
        other => {
            return Err(StartupError::Config(format!(
                "unknown DATA_PROVIDER value: '{other}' (expected: jquants | ibkr | none)"
            )));
        }
    };

    Ok(DailyBarSources {
        daily_bar_source,
        jquants_ingest_client,
    })
}
