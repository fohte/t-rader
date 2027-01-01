#[cfg(test)]
mod tests {
    use super::super::assert_response_eq;
    use crate::testing::{create_test_server, create_test_server_with_llm_gateway};

    #[backend_test_macros::database_test]
    async fn agent_models_returns_empty_list_when_llm_gateway_unconfigured(
        db: gateway_postgres::DatabaseHandle,
    ) {
        let server = create_test_server(db).await;
        let response = server.get("/api/agent-models").await;
        assert_response_eq(
            &response,
            axum::http::StatusCode::OK,
            Some(serde_json::json!({ "models": [] })),
        );
    }

    #[backend_test_macros::database_test]
    async fn agent_models_proxies_llm_gateway_response(db: gateway_postgres::DatabaseHandle) {
        let llm_gateway = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/model_group/info"))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "data": [
                        {
                            "model_group": "sample-model",
                            "providers": ["test-provider"],
                            "max_input_tokens": 12345.0,
                            "max_output_tokens": 6789.0,
                            "supports_reasoning": true,
                        },
                    ],
                })),
            )
            .mount(&llm_gateway)
            .await;

        let server = create_test_server_with_llm_gateway(db, &llm_gateway.uri()).await;
        let response = server.get("/api/agent-models").await;
        assert_response_eq(
            &response,
            axum::http::StatusCode::OK,
            Some(serde_json::json!({
                "models": [
                    {
                        "id": "sample-model",
                        "providers": ["test-provider"],
                        "max_input_tokens": 12345.0,
                        "max_output_tokens": 6789.0,
                        "supports_reasoning": true,
                    },
                ],
            })),
        );
    }

    #[backend_test_macros::database_test]
    async fn agent_models_returns_empty_list_when_llm_gateway_unreachable(
        db: gateway_postgres::DatabaseHandle,
    ) {
        let llm_gateway = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/model_group/info"))
            .respond_with(wiremock::ResponseTemplate::new(503))
            .mount(&llm_gateway)
            .await;

        let server = create_test_server_with_llm_gateway(db, &llm_gateway.uri()).await;
        let response = server.get("/api/agent-models").await;
        assert_response_eq(
            &response,
            axum::http::StatusCode::OK,
            Some(serde_json::json!({ "models": [] })),
        );
    }

    #[backend_test_macros::database_test]
    async fn agent_tools_lists_known_strategy_mcp_tools(db: gateway_postgres::DatabaseHandle) {
        let server = create_test_server(db).await;
        let response = server.get("/api/agent-tools").await;
        // ToolRouter::list_all() は name の昇順でソートして返す
        // json! の再帰上限を超えないよう、期待値を複数の chunk に分ける。
        let tools = [
            serde_json::json!([
                    {"name": "add_earnings_target", "description": "Add a stock or group to the current strategy's earnings targets. Set ref_kind to stock or group. Group ref_id values use axis_key/group_key. Repeating an existing target is a no-op."},
                    {"name": "add_ref_terms", "description": "Add aliases (alternate spellings, abbreviations, former names, etc.) to a first-class reference (stock/indicator/group). Idempotent: terms already registered for the same (ref_kind, ref_id) are silently skipped and excluded from the returned added list. Blank terms are ignored."},
                    {"name": "add_stock_to_group", "description": "Add one stock to a group. Repeating an existing membership is a no-op. The stock ID must exist, and groups on synchronized axes cannot be changed by MCP."},
                    {"name": "capture_dataset", "description": "Capture a stable dataset from a registered provider and return its sealed task-scoped payload reference. Read values in bounded pages with read_execution_payload."},
                    {"name": "check_buyable_qty", "description": "Calculate how many more shares of a symbol can be bought, per constraint (account-wide group ratio caps for each configured group axis and the strategy's remaining unused investable amount), plus the overall minimum and which constraint is binding. Each configured axis checks every group containing the target symbol. Works for symbols not currently held (current_qty is 0). max_additional_qty values are floored to 100-share lots (see lot_size). A constraint with no configured cap reports status=unlimited; a constraint that cannot be computed (missing price, missing group membership for a configured axis, or no investable amount recorded) reports status=unavailable with a reason instead of a possibly-wrong number, and poisons the overall max_qty to unavailable too."},
                    {"name": "create_annotation", "description": "Create a chart annotation. When price_field is set, its value is resolved from a matching daily (1d) query_data bar fetched during this execution. On a resume, an unread annotation created by an earlier attempt of the same execution step is replaced; already-reviewed ones are kept."},
                    {"name": "create_stock_group", "description": "Create a stock group under an existing group axis. The axis must be managed by an agent rather than a synchronization source. Group keys are immutable."},
                    {"name": "eval_indicator", "description": "Evaluate a stored indicator by name. Resolves strategy-scoped indicator first then global. Args are validated against the indicator's input_schema and stdout is validated against output_schema."},
                    {"name": "eval_python", "description": "Run a Python snippet inside an isolated Kata Containers exec Pod and return stdout/stderr/exit_code. Network, subprocess, and persistent filesystem are denied."},
                    {"name": "execute_operation", "description": "Execute a saved custom indicator within the current task. The definition and complete input/output are saved as task-scoped payloads; read them in bounded pages with read_execution_payload. Use payload_inputs to pass authorized sealed payload selections as bounded files. Set numeric_pointers only when numeric values should be available for note citations. Pointers must select numbers under the output payload's value field; omitting them still returns the payload reference."},
                    {"name": "get_document_chunk", "description": "Read a stored document chunk by id with the nearest preceding and following chunks from the same source version, document metadata, a reference to the original version, and stock mentions in the requested chunk. Use neighboring chunk IDs to read further context. Chunk and mention offsets are UTF-8 byte positions in the original body. When as_of is supplied, chunks from a later publication or retrieval are not returned."},
                    {"name": "get_news_content", "description": "Read a news item's stored article body and content retrieval state by id. Use this after search_news when content_status is fetched. If content_status is anything other than fetched, use search_web with the item's title and/or URL to find the page, then use read_page to read it."},
                    {"name": "list_earnings_targets", "description": "List the stocks and groups tracked for earnings by the current strategy, sorted by reference kind and ID."},
                    {"name": "list_group_movers", "description": "Rank groups in an axis by the absolute value of their median constituent return. Returns the constituent count, median return, turnover-weighted return, total average daily turnover, and the five constituents with the highest average daily turnover. Returns are latest close within the inclusive range divided by the latest available close in the 14 calendar days before from, minus one; constituents without such a prior close are excluded. from=to therefore returns the daily change. min_avg_turnover filters individual constituents by their average daily close × volume during the range and defaults to 0. Turnover amounts use each stock's native currency."},
                    {"name": "list_movers", "description": "Rank instruments by daily close return over an inclusive date range and report the strategy's earliest contact in that range. from is compared with the previous available daily close; to uses the latest available close on or before that date, so from=to returns the daily change. direction=up returns gainers, down returns decliners, and abs ranks by absolute return. markets optionally filters by exact stock.market values before ranking, for example プライム, スタンダード, or グロース; omit it to include all markets. min_avg_turnover filters by average daily close × volume in each instrument's native currency; it defaults to 0. avg_turnover is also in the instrument's native currency. limit defaults to 50 and must be between 1 and 100. Unseen instruments have null first_seen_at and seen_via. seen_via is query_data, note, trade, paper_trade, or prediction."},
                    {"name": "list_note_kinds", "description": "List the available note kinds and whether each kind requires human approval."},
                    {"name": "list_notes", "description": "List all notes, newest first. Filter by kind, tag (exact match against frontmatter_json.tags), ref (kind:id), status, and/or updated_after. For ref=stock:<id>, also include notes linked to every group containing that stock; each note is returned once. Set include_pending: true to include notes without a current version, using their latest version. Set include_body: false to omit body_md and save context."},
                    {"name": "list_predictions", "description": "List predictions recorded by the current strategy, newest first. Filter by due_after/due_before (e.g. due_after=today to see only predictions not yet graded)."},
                    {"name": "list_saved_screens", "description": "List saved screener conditions by name, including each condition's filters and sort order. Saved screens can only be changed through the frontend API."},
                    {"name": "list_stock_group_members", "description": "List the stock IDs in a group in ascending order. Stock groups are account-wide and do not belong to the calling strategy."},
                    {"name": "place_paper_order", "description": "Record a paper market order for a Japanese stock. The account is selected from the current x-strategy-id and x-execution-id task purpose; do not choose an account. side must be buy or sell, qty must be a positive multiple of 100, and note_version_id must identify the note version that supports the decision. Versions awaiting approval and versions that are not current are accepted. Orders cannot be edited or cancelled. The daily fill job fills at the opening price of the first daily bar after the order date and rejects orders with insufficient cash/shares or if bars remain unavailable for five trading sessions."},
                    {"name": "query_data", "description": "Fetch OHLCV bars for one or more instruments (up to 100 per call, no duplicates) over a shared date range from the DB. timeframe accepts 1m, 5m, 15m, 1h, 4h, or 1d and defaults to 1d. Intraday requests are limited to 50,000 estimated bars per call, based on inclusive calendar days, instruments, and maximum bars per calendar day. Intraday bars are available for US instruments; 5m, 15m, 1h, and 4h bars are aggregated from 1m data. Results are in the same order as instrument_ids; an instrument with no data returns an empty bars array rather than an error."},
                    {"name": "query_widget", "description": "Evaluate a widget definition. Supported metrics are change, close, turnover, mkt_cap, per, pbr, and indicator; indicator requires by=none, an indicator ID, and no aggregation. Treemap, toplist, and table return cross-sectional rows. Line requires time.range set to 3m, 1y, or an inclusive YYYY-MM-DD..YYYY-MM-DD range of at most one year, and returns dated series points. Pass the widget YAML without a fenced block. Relative ranges use time.as_of when set, otherwise the latest available date is resolved for the requested data. Note widget blocks require time.as_of."},
                    {"name": "query_youtube", "description": "Answer one or more questions about a YouTube video in a single model call. Pass all questions about the same video together because each call rereads the entire video. Include an MM:SS timestamp for every numerical value and every statement attributed to the video. Returns free-form text using the model configured for this tool in agent_graph.tool_models. If the model request times out, the tool returns error -32053. Do not retry the same query; narrow the questions or continue with available context."},
            ]),
            serde_json::json!([
                    {"name": "read_annotations", "description": "List all annotations. Optionally filter by target_symbol."},
                    {"name": "read_calendar", "description": "Read indicator, central-bank, and earnings events for an inclusive date range. Omit from and to to read the current JST week. Earnings for stocks and groups tracked by the current strategy are listed individually; other earnings are summarized by country and date."},
                    {"name": "read_comments", "description": "List review comments attached to a note version or annotation, oldest first. Threads are represented via parent_id. Provide both target_kind and target_id to filter by a target. Omit both to list unresolved comments across all note versions. Optionally filter by resolved."},
                    {"name": "read_execution_payload", "description": "Read a sealed payload belonging to the current task. JSON Pointer selects a value and cursor/limit return a finite page. Staging and incomplete payloads cannot be read."},
                    {"name": "read_fin_summary", "description": "Read a stock's financial disclosures (J-Quants /fins/summary): actual results and company forecasts from earnings reports, plus earnings/dividend forecast revisions, newest first. Quarterly progress rates are decimal ratios of cumulative actuals to the current fiscal year's full-year company forecasts in the same disclosure row (0.5 = 50%); they are null for annual statements and forecast revisions, and when the forecast is missing or <= 0. symbol is the 4-digit code (matched against the 5-digit J-Quants code by its leading 4 characters). When the same disclosure period and document type appears more than once (e.g. a correction), only the one with the highest disclosure number is returned. Fields not reported by the filer (e.g. ordinary_profit under IFRS/US GAAP) are null."},
                    {"name": "read_macro_indicator", "description": "Read daily observations (date + value) for a macro indicator between from and to (inclusive), oldest first. Discover available indicator_id values via search_refs (ref_kind=indicator). Values use source-native units: exchange rates use quoted currency per base currency, index and volatility series use index points, and yields use percentages. Days with no observation (holidays, no update) are simply absent rather than interpolated; USDJPY in particular is batched weekly at the source and can lag by up to about a week, so the last item's date shows how fresh the latest available value is. Returns an empty list if the indicator_id is unknown or has no data in range."},
                    {"name": "read_margin", "description": "Read a stock's margin trading balances: weekly (later daily) margin interest balances (margin_interest) newest first, tagged with the 5-digit J-Quants code and iss_type (1=margin-eligible, 2=loan-eligible, 3=other), plus daily-published margin balances (margin_alert, only for stocks the exchange has designated for daily publication — absence from this list does not mean a zero balance) with pub_reason flags and tse_mrgn_reg_cls. When the same application date has multiple corrections, only the one with the latest publication date is returned. symbol is the 4-digit code (matched against the 5-digit J-Quants code by its leading 4 characters); from/to filter by date (inclusive) and default to no bound."},
                    {"name": "read_note", "description": "Read any note, including its graphs and linked note versions. Omit version_id to read the current version, or the latest version if the note has no current version."},
                    {"name": "read_page", "description": "Read a web page by URL and answer a prompt using the model configured for this tool in agent_graph.tool_models. agent_graph.tool_reasoning_efforts.read_page optionally configures reasoning effort. Use search_web to find URLs, then use read_page to read an article. The answer must use only information in the page, preserve original numbers, dates, names, and quotes, and say when the answer is absent or the content is inaccessible. The answer is limited to 8192 completion tokens. If generation reaches this limit or returns an empty answer, read_page returns error -32052. If the LLM request times out, it returns error -32053. Do not retry the same prompt for either error; narrow the question or continue with available context. Calls are limited per strategy task execution (default 20); agent_graph.tool_limits can override this limit. When both x-subagent-execution-id and x-subagent-definition-key are provided, the matching subagent definition's tool_limits entry adds a per-subagent execution limit; when the tool has no entry, only the task limit applies."},
                    {"name": "read_paper_portfolio", "description": "Read a specified paper account, or select the account for the current x-strategy-id and x-execution-id task purpose when account_id is omitted. Use an account_id returned by read_paper_stats to inspect any account; x-execution-id is required only when account_id is omitted. Returns cash, open positions with latest daily-close valuation, the order history and fill/rejection results, and each order's note_version_id. read_note requires the parent note_id and this value as version_id to inspect the decision version. A strategy scope is required."},
                    {"name": "read_paper_stats", "description": "Compare every paper account. Returns total assets, return since account start and the same-period benchmark return, closed FIFO trade count, benchmark-relative win rate and average winning/losing excess returns, plus unrealized P&L. Returns are decimal ratios (0.05 means 5%). Benchmark return is null if the start or end price is unavailable. Trades without benchmark prices on both fill dates are omitted from trade metrics; win rate is null when no trade can be evaluated, and average returns are null when that outcome group is empty."},
                    {"name": "read_portfolio", "description": "Return account-wide open positions and realized P&L (FIFO) aggregated across all strategies, plus the connecting strategy's own slice, both priced at current market value. Use this to check existing holdings and available investable amount before proposing new trades."},
                    {"name": "read_prediction_stats", "description": "Return calibration stats for the current strategy's graded predictions: the Brier score (mean squared error between each prediction's recorded probability and its 0/1 outcome; lower is better-calibrated) and per-probability-step count/hit_rate (hit_rate is null for steps with zero graded predictions). Predictions are graded automatically once their due_date's daily bar has been ingested; ungraded predictions are excluded entirely, so graded_count can be smaller than the total number of predictions recorded so far."},
                    {"name": "read_sector_short_ratio", "description": "Read a sector's daily short-selling turnover value and short ratio (J-Quants /markets/short-ratio), newest date first. sector is a group key on an axis whose derive_from is tse_sector33; its synchronized code selects the rows. Unknown groups are rejected, and a group without a code returns an error. Each day reports sell_excluding_short_value (non-short sell orders), short_with_restriction_value and short_without_restriction_value (short sell orders, split by whether the uptick price restriction applied), all in yen, plus the derived short_ratio (short turnover / total sell turnover, a fraction, e.g. 0.1 = 10%). All four fields are null on a day with no trading in that sector. from/to filter by date (inclusive) and are both optional."},
                    {"name": "read_shareholding_structure", "description": "Return the ownership structure of a stock (given as a 4-digit symbol) from ingested EDINET filings: large-volume shareholding reports and amendments for the stock (large_volume_reports, newest first, each with document_type, change_reason for amendments, total_shares_ratio/total_shares_ratio_last, and per-holder holding_purpose/shares_ratio/shares_ratio_last — all ratios are fractions, e.g. 0.1 = 10%); the most recent major-shareholders filing's top holders (major_shareholders, ranked); and the company's own most recent cross-shareholding (policy holdings) disclosure, per counterparty (cross_shareholdings, with current/previous shares and book value plus mutual_holding indicating whether the counterparty reciprocally holds this company's stock). Matches EDINET's 5-digit code by its first 4 characters against symbol, since the exact correspondence isn't documented by J-Quants. major_shareholders/cross_shareholdings are null and large_volume_reports is empty when no matching filing has been ingested."},
                    {"name": "read_short_sale_reports", "description": "Read a stock's short-sale position reports (J-Quants /markets/short-sale-report), newest disclosure date first (ties broken by reporter name). Only positions of 0.5% or more of shares outstanding are reportable, so an empty result means no reportable short position, not necessarily no short position at all. Each row is one reporter's report for one disclosure date; short_position_ratio and prev_report_ratio are fractions (e.g. 0.01 = 1%) so their difference is the change since that reporter's previous report (prev_report_ratio/prev_report_date are null on a reporter's first report). symbol is the 4-digit code (matched against the 5-digit J-Quants code by its leading 4 characters). from/to filter by disclosure date (inclusive) and are both optional."},
                    {"name": "read_task_execution_snapshot", "description": "Read the immutable agent configuration and subagent definitions captured when the current task started. Returns a null definition for tasks created before snapshots were available."},
                    {"name": "read_trades", "description": "Return individual trade executions (date, symbol, side, qty, price) across the entire account, using the same account-wide scope as read_portfolio (not limited to the connecting strategy; each trade carries its own strategy_id). Each trade has a notes array of linked note_id/note_version_id pairs; trades without linked notes have an empty array. Pass a linked note_id/version_id to read_note to inspect its version. Optionally filter by symbol and a lower bound on trade date. Use this to inspect the actual fills behind a past decision, newest first."},
                    {"name": "read_valuation", "description": "Read daily J-Quants valuation indicators for a stock, newest first. symbol is the 4-digit code and matches the leading 4 characters of the 5-digit J-Quants code; from/to are inclusive. eps, fwd_eps, and bps are adjusted to the latest daily-bar share basis using later daily-bar adjustment factors. roe, fwd_roe, per, fwd_per, pbr, and mkt_cap are unchanged. roe and fwd_roe are decimal ratios, not percentages. mkt_cap is in millions of yen. Indicators J-Quants cannot calculate are null."},
                    {"name": "record_prediction", "description": "Record a prediction that target_stock_id will outperform or underperform benchmark_stock_id (measured from base_date's close to due_date) with a fixed-step probability (0.55/0.6/0.65/0.7/0.75/0.8/0.85/0.9). Write-once: there is no update or delete tool, since changing a recorded prediction would invalidate later grading."},
                    {"name": "register_stock", "description": "Register a foreign stock using an ISO 3166-1 alpha-2 country code, stock code, name, and exchange name. Japanese stocks are registered by synchronization and cannot be registered here."},
                    {"name": "remove_earnings_target", "description": "Remove a stock or group from the current strategy's earnings targets. Set ref_kind to stock or group. Group ref_id values use axis_key/group_key. Repeating a removal is a no-op."},
                    {"name": "remove_ref_terms", "description": "Remove aliases from a first-class reference (stock/indicator/group). Idempotent: terms not currently registered are silently skipped and excluded from the returned removed list."},
                    {"name": "remove_stock_from_group", "description": "Remove one stock from a group. Repeating a removal for a non-member is a no-op. Groups on synchronized axes cannot be changed by MCP."},
                    {"name": "reply_comment", "description": "Reply to an existing review comment. Posted with author_kind=llm, author_label=analyst."},
                    {"name": "resolve_comment", "description": "Mark a review comment as resolved or unresolved."},
                    {"name": "screen_stocks", "description": "Filter all stocks with the same criteria and ordering as the stock screener. markets matches exact stock.market values. sectors accepts keys from the TSE 33 industry groups; find a group with a partial-name search using search_refs and pass the segment after '/' in its ref_id as the key. PER and PBR are ratios; ROE and dividend yield are percentages; market_cap is in 100 million yen. A stock with no value for a metric is excluded only when a range for that metric is supplied. sort_by accepts id, name, market, sector, close, per, pbr, roe, dividend_yield, or market_cap and defaults to market_cap; sort_order accepts asc or desc and defaults to desc. page is 1-based and defaults to 1; each page contains up to 100 stocks. total_count is the count across all matching pages, and as_of is the latest valuation date."},
                    {"name": "search_documents", "description": "Search stored document chunks by full-text query. Optionally restrict results to a publication and retrieval time or an issuing stock. Each result includes the document issuer, source version metadata, chunk body and offsets, and separately identified stock mentions. Chunk and mention offsets are UTF-8 byte positions in the original body."},
                    {"name": "search_news", "description": "Search news_item by case-insensitive substring match against title, body_snippet, or stored article body, and/or by published_at date range, newest first. Returns content_status (null when no content record exists). Use get_news_content for items with content_status=fetched; otherwise use search_web to find the page and read_page to read it."},
                    {"name": "search_refs", "description": "Search across all first-class reference types (stock, indicator, group) by substring match against id, name, or a registered alias (ref_term), ignoring case and full-width/half-width differences. Returns ref_kind/ref_id/name sorted by name."},
                    {"name": "search_web", "description": "Search the web for a free-form query. Set topic to general (default) or news. Use topic=news only for real-time major current events covered by mainstream media, such as politics or sports. For individual-stock research or Japanese/local-language sources, omit topic, even when searching for recent news; use time_range to limit recency. Optionally set time_range to day, week, month, or year. Returns source articles with their original URLs, publication dates, and snippets. Use search_web to find URLs, then use read_page to read an article. Use this to look into stocks, terms, or themes beyond the available reference data and RSS feeds, or to retrieve a search_news item whose content_status is not fetched by searching its title and/or URL. For items with content_status=fetched, use get_news_content to read the stored article body. Calls are limited per strategy task execution (default 20); agent_graph.tool_limits can override this limit. When both x-subagent-execution-id and x-subagent-definition-key are provided, the matching subagent definition's tool_limits entry adds a per-subagent execution limit; when the tool has no entry, only the task limit applies."},
                    {"name": "update_stock_group", "description": "Update a stock group's name and/or description. Its axis key and group key are immutable; pass description as null to clear it. Groups on synchronized axes cannot be changed by MCP."},
                    {"name": "write_note", "description": "Create a new note or append a version to any existing note. Supply note_id to update; omit it to create. Use title-bearing Markdown links for note references; bare UUIDs in visible body text are blocking errors and cannot be dismissed with warning_dispositions. When citing a note you read, use its body_reference Markdown link. Set kind only when creating a note. Store optional free-form tags in frontmatter_json.tags as an array of strings (for example, [\"sample-label\"]); omit tags when unused. Use [[price:<id>@<date>:<field>]] or [[change:<id>@<start>..<end>:<field>]] to reference matching daily (1d) bars already stored for those dates; query_data is not required. Fields for price and stock change are open, high, low, close, or volume, and stock change resolves to a percentage. Indicator changes use [[change:indicator:<id>@<start>..<end>]] and resolve from observations on both dates to a percentage. Use [[valuation:<id>@<date>:<field>]] for valuation fields per, fwd_per, pbr, roe, fwd_roe, mkt_cap, eps, fwd_eps, or bps, and [[indicator:<id>@<date>]] for an indicator observation. These values resolve from the specified date without query_data. Use [[eval:<evaluation-uuid>:<output-name>]] to reference a numeric output by its top-level key. Keep [[indicator:<id>]] for a plain reference link. Stock-reference chips display the resolved stock name. Do not repeat that name immediately after a [[stock:<id>]] token. If a duplicate-stock-name error is returned, edit the body and retry; warning_dispositions and reasons cannot dismiss it. The references remain in the body while their values are saved separately. Use ```widget fenced blocks in body_md to embed widget definitions; every block must pass widget validation and include time.as_of. Call query_widget with the same YAML to inspect its values. For kinds that require approval, provide change_reason for every version after the first; the new version remains pending until a human approves it. Optionally attach diagrams via graphs (replaces the array wholesale). Use graphs to show relationships, causal links, branches, and procedures instead of listing them in prose. Do not repeat graph content in the body; use the body for information that cannot be represented in a graph, such as judgments, reasons, and sources for numeric values. The warnings array lists unlinked numeric warnings in body_md and graph node/edge labels; graph-label messages include the graph and label location. The diagnostics array reports rule IDs, severity, UTF-8 byte ranges, and optional text edits for Markdown body findings. A write is rejected until each warning is fixed or covered by warning_dispositions with its id and a non-empty reason; a successful write means all warnings were covered. For price and relative warnings, if a value is not a stock price or stock price change rate, keep it in its current location and dismiss the warning with a non-empty reason in warning_dispositions instead of deleting it. For bar-count warnings, replace the candle count with the start and end dates. IDs use warning type, exact text, and occurrence order. If earlier identical warnings are removed, prior IDs for that same warning type and text still count toward the remaining occurrences. Idempotent within an execution step, even across a resume: repeated create calls (omitting note_id) for the same step collapse onto a single note instead of creating duplicates."},
            ]),
        ]
        .into_iter()
        .flat_map(|chunk| match chunk {
            serde_json::Value::Array(values) => values,
            value => vec![value],
        })
        .collect::<Vec<_>>();
        let tools = tools
            .into_iter()
            .map(|mut tool| {
                if tool["name"] == "write_note" {
                    let description = tool["description"]
                        .as_str()
                        .expect("tool description is a string");
                    tool["description"] = serde_json::Value::String(description.replace(
                        "a successful write means all warnings were covered. For price and relative warnings,",
                        "a successful write means all warnings were covered. If warning_dispositions is non-empty, the version remains unread and non-current until a human reviews each recorded value, location, and reason and explicitly confirms the exception during approval; note-kind auto-approval does not make it current. The tool does not accept a status field, and a version with non-empty warning_dispositions cannot be saved with status=approved. For price and relative warnings,",
                    ));
                }
                tool
            })
            .collect::<Vec<_>>();
        assert_response_eq(
            &response,
            axum::http::StatusCode::OK,
            Some(serde_json::json!({ "tools": tools })),
        );
    }
}
