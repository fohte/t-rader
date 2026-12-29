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
use core_application::tavily_credit_budget::TavilyCreditBudgetConfig;
use core_application::web_search::SharedWebSearchClient;
use gateway_kata_exec::{HttpKataExecutor, KataExecutorConfig};
use gateway_litellm::LiteLlmClient as LlmGatewayClient;
use gateway_postgres::DatabaseHandle;
use gateway_tavily::TavilyClient;

use crate::startup::StartupError;

pub(super) fn build_router(
    is_run_job: bool,
    strategy_task_reconcile: StrategyTaskReconcileUseCases,
    agent_task_client: SharedAgentTaskClient,
    daily_bar_source: Option<SharedDailyBarSource>,
    use_cases: backend::services::use_cases::UseCases,
    app_db: DatabaseHandle,
) -> Result<Option<Router>, StartupError> {
    if is_run_job {
        return Ok(None);
    }

    // disabled client でも空 token による webhook 認証のすり抜けを許さない。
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

    Ok(Some(create_router(
        state,
        agent_webhook_state,
        external_webhook_state,
        use_cases,
        daily_bar_source,
        Some(tavily_credit_budget),
        app_db,
    )))
}

pub(super) fn tavily_credit_budget_config_from_env() -> Option<TavilyCreditBudgetConfig> {
    let account_id = std::env::var("TAVILY_CREDIT_ACCOUNT_ID").ok();
    let paygo_disabled = std::env::var("TAVILY_PAYGO_DISABLED").ok();
    tavily_credit_budget_config(account_id.as_deref(), paygo_disabled.as_deref())
}

fn tavily_credit_budget_config(
    account_id: Option<&str>,
    paygo_disabled: Option<&str>,
) -> Option<TavilyCreditBudgetConfig> {
    let paygo_disabled_confirmed = paygo_disabled == Some("true");
    account_id
        .filter(|value| !value.trim().is_empty())
        .and_then(|account_id| {
            TavilyCreditBudgetConfig::free_tier(account_id.to_owned(), paygo_disabled_confirmed)
        })
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::tavily_credit_budget_config;

    #[rstest]
    #[case::missing(None, false)]
    #[case::false_value(Some("false"), false)]
    #[case::case_mismatch(Some("TRUE"), false)]
    #[case::confirmed(Some("true"), true)]
    fn tavily_credit_budget_requires_explicit_paygo_confirmation(
        #[case] paygo_disabled: Option<&str>,
        #[case] expected_enabled: bool,
    ) {
        assert_eq!(
            tavily_credit_budget_config(Some("example-account"), paygo_disabled).is_some(),
            expected_enabled,
        );
    }

    #[test]
    fn tavily_credit_budget_requires_an_account_id() {
        assert_eq!(tavily_credit_budget_config(None, Some("true")), None,);
    }
}
