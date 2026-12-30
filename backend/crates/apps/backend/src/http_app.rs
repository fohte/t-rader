use std::sync::Arc;

use axum::Router;
use backend::{
    build_agent_webhook_state, build_external_webhook_state, build_http_state, create_router,
};
use core_application::agent_task_client::SharedAgentTaskClient;
use core_application::daily_bar_source::SharedDailyBarSource;
use core_application::kata_exec::{KataExecutor, SharedKataExecutor};
use core_application::llm_client::SharedLlmClient;
use core_application::strategy_task::StrategyTaskReconcileUseCases;
use core_application::web_search::SharedWebSearchClient;
use gateway_kata_exec::{HttpKataExecutor, KataExecutorConfig};
use gateway_litellm::LiteLlmClient as LlmGatewayClient;
use gateway_postgres::DatabaseHandle;
use gateway_tavily::TavilyClient;

use crate::startup::{StartupError, tavily_credit_budget_config_from_env};

pub(super) fn build_router(
    strategy_task_reconcile: StrategyTaskReconcileUseCases,
    agent_task_client: SharedAgentTaskClient,
    daily_bar_source: Option<SharedDailyBarSource>,
    use_cases: backend::services::use_cases::UseCases,
    app_db: DatabaseHandle,
) -> Result<Router, StartupError> {
    // agent_task_client が無効でも webhook token は必須にする。handler はヘッダー未設定時に
    // 空文字を照合するため、空 token だと認証が成立する。
    let agent_webhook_token = std::env::var("AGENT_WEBHOOK_TOKEN")
        .ok()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            StartupError::Config("AGENT_WEBHOOK_TOKEN environment variable is not set".to_string())
        })?;

    let kata_executor: Option<SharedKataExecutor> = match KataExecutorConfig::from_env() {
        Some(config) => match HttpKataExecutor::new(config) {
            Ok(executor) => {
                tracing::info!("kata executor initialized");
                let arc: Arc<dyn KataExecutor + Send + Sync> = Arc::new(executor);
                Some(arc)
            }
            Err(error) => {
                return Err(StartupError::Config(format!(
                    "failed to initialize kata executor: {error}"
                )));
            }
        },
        None => {
            tracing::warn!(
                "KATA_EXEC_API_URL が未設定のため、kata executor を無効化して起動します"
            );
            None
        }
    };

    let llm_gateway_client =
        LlmGatewayClient::from_env().map(|client| Arc::new(client) as SharedLlmClient);
    let tavily_client = TavilyClient::from_env();
    let credential_generation = tavily_client
        .as_ref()
        .map(TavilyClient::credential_generation);
    let web_search_client = tavily_client.map(|client| Arc::new(client) as SharedWebSearchClient);
    let tavily_credit_budget_config = tavily_credit_budget_config_from_env();
    if tavily_credit_budget_config.is_none() {
        tracing::warn!(
            "TAVILY_CREDIT_ACCOUNT_ID または TAVILY_PAYGO_DISABLED が未確認または不正なため、Tavily 呼出を fail closed にします"
        );
    }
    let tavily_credit_budget = use_cases.tavily_credit_budget(
        web_search_client,
        tavily_credit_budget_config,
        credential_generation,
    );
    let agent_webhook_state =
        build_agent_webhook_state(strategy_task_reconcile, agent_webhook_token);
    let external_webhook_state =
        build_external_webhook_state(&use_cases, agent_task_client.clone());
    let state = build_http_state(
        &use_cases,
        agent_task_client,
        kata_executor,
        llm_gateway_client,
    );

    Ok(create_router(
        state,
        agent_webhook_state,
        external_webhook_state,
        use_cases,
        daily_bar_source,
        Some(tavily_credit_budget),
        app_db,
    ))
}
