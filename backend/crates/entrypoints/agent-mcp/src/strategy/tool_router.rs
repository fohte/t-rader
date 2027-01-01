//! `#[tool_router]` による tool 登録。
//!
//! 各メソッドは ctx から検証済み `StrategyScope` (と必要なら execution_id) を作り、対応する
//! ドメインモジュールの `*_inner` に委譲するだけの薄いラッパー。

mod calendar;
mod documents;
mod execution_payload;
mod graph_execution;
mod movers;
mod news;
mod paper_trade;
mod predictions;
mod saved_screens;
mod screener;
mod stock_groups;
mod stock_registration;
mod strategy_earnings_targets;
mod widgets;

use std::borrow::Cow;

use rmcp::ErrorData as McpError;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, Implementation, ServerCapabilities, ServerInfo,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};

use super::dto::{
    CheckBuyableQtyParams, CheckBuyableQtyResult, CreateAnnotationParams, CreateAnnotationResult,
    EvalIndicatorParams, EvalIndicatorResult, EvalPythonParams, EvalPythonResult,
    ListNoteKindsResult, ListNotesParams, ListNotesResult, NoteDto, QueryDataParams,
    QueryDataResult, QueryYoutubeParams, QueryYoutubeResult, ReadAnnotationsParams,
    ReadAnnotationsResult, ReadCommentsParams, ReadCommentsResult, ReadFinSummaryParams,
    ReadFinSummaryResult, ReadMacroIndicatorParams, ReadMacroIndicatorResult, ReadNoteParams,
    ReadPageParams, ReadPageResult, ReadPortfolioResult, ReadSectorShortRatioParams,
    ReadSectorShortRatioResult, ReadShareholdingStructureParams, ReadShareholdingStructureResult,
    ReadShortSaleReportsParams, ReadShortSaleReportsResult, ReadTradesParams, ReadTradesResult,
    ReadValuationParams, ReadValuationResult, ReplyCommentParams, ReplyCommentResult,
    ResolveCommentParams, ResolveCommentResult, SearchWebParams, SearchWebResult, WriteNoteParams,
    WriteNoteResult,
};
use super::margin::{ReadMarginParams, ReadMarginResult};
use super::read_page::{TOOL_NAME as READ_PAGE_TOOL_NAME, tool_reasoning_effort_from_ctx};
use super::ref_terms::{
    AddRefTermsParams, AddRefTermsResult, RemoveRefTermsParams, RemoveRefTermsResult,
};
use super::refs::{SearchRefsParams, SearchRefsResult};
use super::youtube::TOOL_NAME as QUERY_YOUTUBE_TOOL_NAME;
use super::{
    StrategyServer, execution_id_from_ctx, execution_step_id_from_ctx, execution_task_id_from_ctx,
    internal_error, tool_model_from_ctx,
};

#[tool_router(router = base_tool_router, vis = "pub(super)")]
impl StrategyServer {
    /// 利用できるノート種別を返す
    #[tool(
        name = "list_note_kinds",
        description = "List the available note kinds and whether each kind requires human approval.",
        annotations(read_only_hint = true)
    )]
    async fn list_note_kinds(
        &self,
        _ctx: RequestContext<RoleServer>,
    ) -> Result<Json<ListNoteKindsResult>, McpError> {
        self.list_note_kinds_inner().await.map(Json)
    }

    /// 複数銘柄 + 期間で指定した時間足のバーデータをまとめて取得する
    #[tool(
        name = "query_data",
        description = "Fetch OHLCV bars for one or more instruments (up to 100 per call, no duplicates) over a shared date range from the DB. timeframe accepts 1m, 5m, 15m, 1h, 4h, or 1d and defaults to 1d. Intraday requests are limited to 50,000 estimated bars per call, based on inclusive calendar days, instruments, and maximum bars per calendar day. Intraday bars are available for US instruments; 5m, 15m, 1h, and 4h bars are aggregated from 1m data. Results are in the same order as instrument_ids; an instrument with no data returns an empty bars array rather than an error.",
        annotations(read_only_hint = true)
    )]
    async fn query_data(
        &self,
        Parameters(params): Parameters<QueryDataParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<QueryDataResult>, McpError> {
        let scope = self.strategy_scope_from_ctx(&ctx).await?;
        let execution_step_id = execution_step_id_from_ctx(&ctx);
        self.query_data_inner(scope, execution_step_id, params)
            .await
            .map(Json)
    }

    /// ノートを作成または更新する
    #[tool(
        name = "write_note",
        description = "Create a new note or append a version to any existing note. Supply note_id to update; omit it to create. Use title-bearing Markdown links for note references; bare UUIDs in visible body text are blocking errors and cannot be dismissed with warning_dispositions. When citing a note you read, use its body_reference Markdown link. Set kind only when creating a note. Store optional free-form tags in frontmatter_json.tags as an array of strings (for example, [\"sample-label\"]); omit tags when unused. Use [[price:<id>@<date>:<field>]] or [[change:<id>@<start>..<end>:<field>]] to reference matching daily (1d) bars already stored for those dates; query_data is not required. Fields for price and stock change are open, high, low, close, or volume, and stock change resolves to a percentage. Indicator changes use [[change:indicator:<id>@<start>..<end>]] and resolve from observations on both dates to a percentage. Use [[valuation:<id>@<date>:<field>]] for valuation fields per, fwd_per, pbr, roe, fwd_roe, mkt_cap, eps, fwd_eps, or bps, and [[indicator:<id>@<date>]] for an indicator observation. These values resolve from the specified date without query_data. Use [[eval:<evaluation-uuid>:<output-name>]] to reference a numeric output by its top-level key. Keep [[indicator:<id>]] for a plain reference link. Stock-reference chips display the resolved stock name. Do not repeat that name immediately after a [[stock:<id>]] token. If a duplicate-stock-name error is returned, edit the body and retry; warning_dispositions and reasons cannot dismiss it. The references remain in the body while their values are saved separately. Use ```widget fenced blocks in body_md to embed widget definitions; every block must pass widget validation and include time.as_of. Call query_widget with the same YAML to inspect its values. For kinds that require approval, provide change_reason for every version after the first; the new version remains pending until a human approves it. Optionally attach diagrams via graphs (replaces the array wholesale). Use graphs to show relationships, causal links, branches, and procedures instead of listing them in prose. Do not repeat graph content in the body; use the body for information that cannot be represented in a graph, such as judgments, reasons, and sources for numeric values. The warnings array lists unlinked numeric warnings in body_md and graph node/edge labels; graph-label messages include the graph and label location. The diagnostics array reports rule IDs, severity, UTF-8 byte ranges, and optional text edits for Markdown body findings. A write is rejected until each warning is fixed or covered by warning_dispositions with its id and a non-empty reason; a successful write means all warnings were covered. If warning_dispositions is non-empty, the version remains unread and non-current until a human reviews each recorded value, location, and reason and explicitly confirms the exception during approval; note-kind auto-approval does not make it current. The tool does not accept a status field, and a version with non-empty warning_dispositions cannot be saved with status=approved. For price and relative warnings, if a value is not a stock price or stock price change rate, keep it in its current location and dismiss the warning with a non-empty reason in warning_dispositions instead of deleting it. For bar-count warnings, replace the candle count with the start and end dates. IDs use warning type, exact text, and occurrence order. If earlier identical warnings are removed, prior IDs for that same warning type and text still count toward the remaining occurrences. Idempotent within an execution step, even across a resume: repeated create calls (omitting note_id) for the same step collapse onto a single note instead of creating duplicates."
    )]
    async fn write_note(
        &self,
        Parameters(params): Parameters<WriteNoteParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<WriteNoteResult>, McpError> {
        self.strategy_scope_from_ctx(&ctx).await?;
        // a2a_task_id を含めず execution_step_id 部分のみをキーにする。resume で
        // a2a_task_id (= x-execution-id の task_id 部分) が変わっても、同じステップが
        // 書くノートが 1 件に収束するようにするため。
        let execution_id = execution_step_id_from_ctx(&ctx).map(|id| id.to_string());
        self.write_note_inner(execution_id, params).await.map(Json)
    }

    /// ノートを読み出す
    #[tool(
        name = "read_note",
        description = "Read any note, including its graphs and linked note versions. Omit version_id to read the current version, or the latest version if the note has no current version.",
        annotations(read_only_hint = true)
    )]
    async fn read_note(
        &self,
        Parameters(params): Parameters<ReadNoteParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<NoteDto>, McpError> {
        self.strategy_scope_from_ctx(&ctx).await?;
        self.read_note_inner(params).await.map(Json)
    }

    /// 全ノート一覧を返す (新しい順)
    #[tool(
        name = "list_notes",
        description = "List all notes, newest first. Filter by kind, tag (exact match against frontmatter_json.tags), ref (kind:id), status, and/or updated_after. For ref=stock:<id>, also include notes linked to every group containing that stock; each note is returned once. Set include_pending: true to include notes without a current version, using their latest version. Set include_body: false to omit body_md and save context.",
        annotations(read_only_hint = true)
    )]
    async fn list_notes(
        &self,
        Parameters(params): Parameters<ListNotesParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<ListNotesResult>, McpError> {
        self.strategy_scope_from_ctx(&ctx).await?;
        self.list_notes_inner(params).await.map(Json)
    }

    /// アノテーションを作成する
    #[tool(
        name = "create_annotation",
        description = "Create a chart annotation. When price_field is set, its value is resolved from a matching daily (1d) query_data bar fetched during this execution. On a resume, an unread annotation created by an earlier attempt of the same execution step is replaced; already-reviewed ones are kept."
    )]
    async fn create_annotation(
        &self,
        Parameters(params): Parameters<CreateAnnotationParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<CreateAnnotationResult>, McpError> {
        self.strategy_scope_from_ctx(&ctx).await?;
        let execution_step_id = execution_step_id_from_ctx(&ctx);
        let execution_task_id = execution_task_id_from_ctx(&ctx);
        self.create_annotation_inner(execution_step_id, execution_task_id, params)
            .await
            .map(Json)
    }

    /// 全アノテーション一覧を返す
    #[tool(
        name = "read_annotations",
        description = "List all annotations. Optionally filter by target_symbol.",
        annotations(read_only_hint = true)
    )]
    async fn read_annotations(
        &self,
        Parameters(params): Parameters<ReadAnnotationsParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<ReadAnnotationsResult>, McpError> {
        self.strategy_scope_from_ctx(&ctx).await?;
        self.read_annotations_inner(params).await.map(Json)
    }

    /// ノート / アノテーションに付いたレビューコメントを読み出す
    #[tool(
        name = "read_comments",
        description = "List review comments attached to a note version or annotation, oldest first. Threads are represented via parent_id. Provide both target_kind and target_id to filter by a target. Omit both to list unresolved comments across all note versions. Optionally filter by resolved.",
        annotations(read_only_hint = true)
    )]
    async fn read_comments(
        &self,
        Parameters(params): Parameters<ReadCommentsParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<ReadCommentsResult>, McpError> {
        self.strategy_scope_from_ctx(&ctx).await?;
        self.read_comments_inner(params).await.map(Json)
    }

    /// レビューコメントを解決済み/未解決に切り替える
    #[tool(
        name = "resolve_comment",
        description = "Mark a review comment as resolved or unresolved."
    )]
    async fn resolve_comment(
        &self,
        Parameters(params): Parameters<ResolveCommentParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<ResolveCommentResult>, McpError> {
        self.strategy_scope_from_ctx(&ctx).await?;
        self.resolve_comment_inner(params).await.map(Json)
    }

    /// レビューコメントに返信する
    #[tool(
        name = "reply_comment",
        description = "Reply to an existing review comment. Posted with author_kind=llm, author_label=analyst."
    )]
    async fn reply_comment(
        &self,
        Parameters(params): Parameters<ReplyCommentParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<ReplyCommentResult>, McpError> {
        self.strategy_scope_from_ctx(&ctx).await?;
        self.reply_comment_inner(params).await.map(Json)
    }

    /// Python コードを exec Pod で実行する
    #[tool(
        name = "eval_python",
        description = "Run a Python snippet inside an isolated Kata Containers exec Pod and return stdout/stderr/exit_code. Network, subprocess, and persistent filesystem are denied."
    )]
    async fn eval_python(
        &self,
        Parameters(params): Parameters<EvalPythonParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<EvalPythonResult>, McpError> {
        let scope = self.strategy_scope_from_ctx(&ctx).await?;
        self.eval_python_inner(scope, params).await.map(Json)
    }

    /// 永続化された indicator (戦略 scope 優先) を exec Pod 上で評価する
    #[tool(
        name = "eval_indicator",
        description = "Evaluate a stored indicator by name. Resolves strategy-scoped indicator first then global. Args are validated against the indicator's input_schema and stdout is validated against output_schema."
    )]
    async fn eval_indicator(
        &self,
        Parameters(params): Parameters<EvalIndicatorParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<EvalIndicatorResult>, McpError> {
        let scope = self.strategy_scope_from_ctx(&ctx).await?;
        self.eval_indicator_inner(scope, params).await.map(Json)
    }

    /// YouTube 動画について複数の質問にまとめて回答する
    #[tool(
        name = "query_youtube",
        description = "Answer one or more questions about a YouTube video in a single model call. Pass all questions about the same video together because each call rereads the entire video. Include an MM:SS timestamp for every numerical value and every statement attributed to the video. Returns free-form text using the model configured for this tool in agent_graph.tool_models. If the model request times out, the tool returns error -32053. Do not retry the same query; narrow the questions or continue with available context.",
        annotations(read_only_hint = true)
    )]
    async fn query_youtube(
        &self,
        Parameters(params): Parameters<QueryYoutubeParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<QueryYoutubeResult>, McpError> {
        let scope = self.strategy_scope_from_ctx(&ctx).await?;
        let model = tool_model_from_ctx(&ctx, QUERY_YOUTUBE_TOOL_NAME)?;
        self.query_youtube_inner(scope, model, params)
            .await
            .map(Json)
    }

    /// URL のページ本文をモデルに読ませ、質問への回答を返す
    #[tool(
        name = "read_page",
        description = "Read a web page by URL and answer a prompt using the model configured for this tool in agent_graph.tool_models. agent_graph.tool_reasoning_efforts.read_page optionally configures reasoning effort. Use search_web to find URLs, then use read_page to read an article. The answer must use only information in the page, preserve original numbers, dates, names, and quotes, and say when the answer is absent or the content is inaccessible. The answer is limited to 8192 completion tokens. If generation reaches this limit or returns an empty answer, read_page returns error -32052. If the LLM request times out, it returns error -32053. Do not retry the same prompt for either error; narrow the question or continue with available context. Calls are limited per strategy task execution (default 20); agent_graph.tool_limits can override this limit. When both x-subagent-execution-id and x-subagent-definition-key are provided, the matching subagent definition's tool_limits entry adds a per-subagent execution limit; when the tool has no entry, only the task limit applies.",
        annotations(read_only_hint = true)
    )]
    async fn read_page(
        &self,
        Parameters(params): Parameters<ReadPageParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<ReadPageResult>, McpError> {
        let scope = self.strategy_scope_from_ctx(&ctx).await?;
        let model = tool_model_from_ctx(&ctx, READ_PAGE_TOOL_NAME)?;
        let reasoning_effort = tool_reasoning_effort_from_ctx(&ctx, READ_PAGE_TOOL_NAME)?;
        let arguments = serde_json::to_value(&params).map_err(|error| {
            internal_error(format!("failed to encode read_page request: {error}"))
        })?;
        let (call_id, fingerprint) =
            tavily_call_identity(&ctx, scope.id(), READ_PAGE_TOOL_NAME, arguments)?;
        self.read_page_inner(scope, model, reasoning_effort, params, call_id, fingerprint)
            .await
            .map(Json)
    }

    /// Tavily で web 検索し、記事の出典とスニペットを返す
    #[tool(
        name = "search_web",
        description = "Search the web for a free-form query. Set topic to general (default) or news. Use topic=news only for real-time major current events covered by mainstream media, such as politics or sports. For individual-stock research or Japanese/local-language sources, omit topic, even when searching for recent news; use time_range to limit recency. Optionally set time_range to day, week, month, or year. Returns source articles with their original URLs, publication dates, and snippets. Use search_web to find URLs, then use read_page to read an article. Use this to look into stocks, terms, or themes beyond the available reference data and RSS feeds, or to retrieve a search_news item whose content_status is not fetched by searching its title and/or URL. For items with content_status=fetched, use get_news_content to read the stored article body. Calls are limited per strategy task execution (default 20); agent_graph.tool_limits can override this limit. When both x-subagent-execution-id and x-subagent-definition-key are provided, the matching subagent definition's tool_limits entry adds a per-subagent execution limit; when the tool has no entry, only the task limit applies.",
        annotations(read_only_hint = true)
    )]
    async fn search_web(
        &self,
        Parameters(params): Parameters<SearchWebParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<SearchWebResult>, McpError> {
        let scope = self.strategy_scope_from_ctx(&ctx).await?;
        let arguments = serde_json::to_value(&params).map_err(|error| {
            internal_error(format!("failed to encode search_web request: {error}"))
        })?;
        let (call_id, fingerprint) =
            tavily_call_identity(&ctx, scope.id(), "search_web", arguments)?;
        self.search_web_inner(params, call_id, fingerprint, scope.id().to_string())
            .await
            .map(Json)
    }

    /// 口座全体 (全戦略横断) の保有銘柄と実現損益、および接続元戦略のスライスを時価で返す
    #[tool(
        name = "read_portfolio",
        description = "Return account-wide open positions and realized P&L (FIFO) aggregated across all strategies, plus the connecting strategy's own slice, both priced at current market value. Use this to check existing holdings and available investable amount before proposing new trades.",
        annotations(read_only_hint = true)
    )]
    async fn read_portfolio(
        &self,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<ReadPortfolioResult>, McpError> {
        let scope = self.strategy_scope_from_ctx(&ctx).await?;
        self.read_portfolio_inner(scope).await.map(Json)
    }

    /// 個々の約定を account-wide (全戦略横断) で返す
    #[tool(
        name = "read_trades",
        description = "Return individual trade executions (date, symbol, side, qty, price) across the entire account, using the same account-wide scope as read_portfolio (not limited to the connecting strategy; each trade carries its own strategy_id). Each trade has a notes array of linked note_id/note_version_id pairs; trades without linked notes have an empty array. Pass a linked note_id/version_id to read_note to inspect its version. Optionally filter by symbol and a lower bound on trade date. Use this to inspect the actual fills behind a past decision, newest first.",
        annotations(read_only_hint = true)
    )]
    async fn read_trades(
        &self,
        Parameters(params): Parameters<ReadTradesParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<ReadTradesResult>, McpError> {
        let scope = self.strategy_scope_from_ctx(&ctx).await?;
        self.read_trades_inner(scope, params).await.map(Json)
    }

    /// 指定銘柄をあと何株買えるかを、制約ごとの上限株数とともに返す
    #[tool(
        name = "check_buyable_qty",
        description = "Calculate how many more shares of a symbol can be bought, per constraint (account-wide group ratio caps for each configured group axis and the strategy's remaining unused investable amount), plus the overall minimum and which constraint is binding. Each configured axis checks every group containing the target symbol. Works for symbols not currently held (current_qty is 0). max_additional_qty values are floored to 100-share lots (see lot_size). A constraint with no configured cap reports status=unlimited; a constraint that cannot be computed (missing price, missing group membership for a configured axis, or no investable amount recorded) reports status=unavailable with a reason instead of a possibly-wrong number, and poisons the overall max_qty to unavailable too.",
        annotations(read_only_hint = true)
    )]
    async fn check_buyable_qty(
        &self,
        Parameters(params): Parameters<CheckBuyableQtyParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<CheckBuyableQtyResult>, McpError> {
        let scope = self.strategy_scope_from_ctx(&ctx).await?;
        self.check_buyable_qty_inner(scope, params).await.map(Json)
    }

    /// 銘柄の保有構造 (大量保有報告書・大株主状況・政策保有株式) を返す
    #[tool(
        name = "read_shareholding_structure",
        description = "Return the ownership structure of a stock (given as a 4-digit symbol) from ingested EDINET filings: large-volume shareholding reports and amendments for the stock (large_volume_reports, newest first, each with document_type, change_reason for amendments, total_shares_ratio/total_shares_ratio_last, and per-holder holding_purpose/shares_ratio/shares_ratio_last — all ratios are fractions, e.g. 0.1 = 10%); the most recent major-shareholders filing's top holders (major_shareholders, ranked); and the company's own most recent cross-shareholding (policy holdings) disclosure, per counterparty (cross_shareholdings, with current/previous shares and book value plus mutual_holding indicating whether the counterparty reciprocally holds this company's stock). Matches EDINET's 5-digit code by its first 4 characters against symbol, since the exact correspondence isn't documented by J-Quants. major_shareholders/cross_shareholdings are null and large_volume_reports is empty when no matching filing has been ingested.",
        annotations(read_only_hint = true)
    )]
    async fn read_shareholding_structure(
        &self,
        Parameters(params): Parameters<ReadShareholdingStructureParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<ReadShareholdingStructureResult>, McpError> {
        let scope = self.strategy_scope_from_ctx(&ctx).await?;
        self.read_shareholding_structure_inner(scope, params)
            .await
            .map(Json)
    }

    /// 銘柄の空売り残高報告を新しい順に返す
    #[tool(
        name = "read_short_sale_reports",
        description = "Read a stock's short-sale position reports (J-Quants /markets/short-sale-report), newest disclosure date first (ties broken by reporter name). Only positions of 0.5% or more of shares outstanding are reportable, so an empty result means no reportable short position, not necessarily no short position at all. Each row is one reporter's report for one disclosure date; short_position_ratio and prev_report_ratio are fractions (e.g. 0.01 = 1%) so their difference is the change since that reporter's previous report (prev_report_ratio/prev_report_date are null on a reporter's first report). symbol is the 4-digit code (matched against the 5-digit J-Quants code by its leading 4 characters). from/to filter by disclosure date (inclusive) and are both optional.",
        annotations(read_only_hint = true)
    )]
    async fn read_short_sale_reports(
        &self,
        Parameters(params): Parameters<ReadShortSaleReportsParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<ReadShortSaleReportsResult>, McpError> {
        let scope = self.strategy_scope_from_ctx(&ctx).await?;
        self.read_short_sale_reports_inner(scope, params)
            .await
            .map(Json)
    }

    /// 業種別の空売りの売買代金と空売り比率を日ごとに返す
    #[tool(
        name = "read_sector_short_ratio",
        description = "Read a sector's daily short-selling turnover value and short ratio (J-Quants /markets/short-ratio), newest date first. sector is a group key on an axis whose derive_from is tse_sector33; its synchronized code selects the rows. Unknown groups are rejected, and a group without a code returns an error. Each day reports sell_excluding_short_value (non-short sell orders), short_with_restriction_value and short_without_restriction_value (short sell orders, split by whether the uptick price restriction applied), all in yen, plus the derived short_ratio (short turnover / total sell turnover, a fraction, e.g. 0.1 = 10%). All four fields are null on a day with no trading in that sector. from/to filter by date (inclusive) and are both optional.",
        annotations(read_only_hint = true)
    )]
    async fn read_sector_short_ratio(
        &self,
        Parameters(params): Parameters<ReadSectorShortRatioParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<ReadSectorShortRatioResult>, McpError> {
        let scope = self.strategy_scope_from_ctx(&ctx).await?;
        self.read_sector_short_ratio_inner(scope, params)
            .await
            .map(Json)
    }

    /// マクロ指標 (ドル円, VIX, 米10年債利回り, 日経225, 米国株価指数等) の日次観測値を期間指定で返す
    #[tool(
        name = "read_macro_indicator",
        description = "Read daily observations (date + value) for a macro indicator between from and to (inclusive), oldest first. Discover available indicator_id values via search_refs (ref_kind=indicator). Values use source-native units: exchange rates use quoted currency per base currency, index and volatility series use index points, and yields use percentages. Days with no observation (holidays, no update) are simply absent rather than interpolated; USDJPY in particular is batched weekly at the source and can lag by up to about a week, so the last item's date shows how fresh the latest available value is. Returns an empty list if the indicator_id is unknown or has no data in range.",
        annotations(read_only_hint = true)
    )]
    async fn read_macro_indicator(
        &self,
        Parameters(params): Parameters<ReadMacroIndicatorParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<ReadMacroIndicatorResult>, McpError> {
        self.strategy_scope_from_ctx(&ctx).await?;
        self.read_macro_indicator_inner(params).await.map(Json)
    }

    /// 参照型 (stock/indicator/group) を id/name/別名の部分一致で横断検索する
    #[tool(
        name = "search_refs",
        description = "Search across all first-class reference types (stock, indicator, group) by substring match against id, name, or a registered alias (ref_term), ignoring case and full-width/half-width differences. Returns ref_kind/ref_id/name sorted by name.",
        annotations(read_only_hint = true)
    )]
    async fn search_refs(
        &self,
        Parameters(params): Parameters<SearchRefsParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<SearchRefsResult>, McpError> {
        self.strategy_scope_from_ctx(&ctx).await?;
        self.search_refs_inner(params).await.map(Json)
    }

    /// 参照型に別名 (表記揺れ・略称・旧社名等) を追加する
    #[tool(
        name = "add_ref_terms",
        description = "Add aliases (alternate spellings, abbreviations, former names, etc.) to a first-class reference (stock/indicator/group). Idempotent: terms already registered for the same (ref_kind, ref_id) are silently skipped and excluded from the returned added list. Blank terms are ignored."
    )]
    async fn add_ref_terms(
        &self,
        Parameters(params): Parameters<AddRefTermsParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<AddRefTermsResult>, McpError> {
        self.strategy_scope_from_ctx(&ctx).await?;
        self.add_ref_terms_inner(params).await.map(Json)
    }

    /// 参照型から別名を削除する
    #[tool(
        name = "remove_ref_terms",
        description = "Remove aliases from a first-class reference (stock/indicator/group). Idempotent: terms not currently registered are silently skipped and excluded from the returned removed list."
    )]
    async fn remove_ref_terms(
        &self,
        Parameters(params): Parameters<RemoveRefTermsParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<RemoveRefTermsResult>, McpError> {
        self.strategy_scope_from_ctx(&ctx).await?;
        self.remove_ref_terms_inner(params).await.map(Json)
    }

    /// 銘柄の財務情報 (決算短信の実績・会社予想、業績予想/配当予想の修正) を新しい順に返す
    #[tool(
        name = "read_fin_summary",
        description = "Read a stock's financial disclosures (J-Quants /fins/summary): actual results and company forecasts from earnings reports, plus earnings/dividend forecast revisions, newest first. Quarterly progress rates are decimal ratios of cumulative actuals to the current fiscal year's full-year company forecasts in the same disclosure row (0.5 = 50%); they are null for annual statements and forecast revisions, and when the forecast is missing or <= 0. symbol is the 4-digit code (matched against the 5-digit J-Quants code by its leading 4 characters). When the same disclosure period and document type appears more than once (e.g. a correction), only the one with the highest disclosure number is returned. Fields not reported by the filer (e.g. ordinary_profit under IFRS/US GAAP) are null.",
        annotations(read_only_hint = true)
    )]
    async fn read_fin_summary(
        &self,
        Parameters(params): Parameters<ReadFinSummaryParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<ReadFinSummaryResult>, McpError> {
        let scope = self.strategy_scope_from_ctx(&ctx).await?;
        self.read_fin_summary_inner(scope, params).await.map(Json)
    }

    /// 銘柄の日次バリュエーション指標を新しい順に返す
    #[tool(
        name = "read_valuation",
        description = "Read daily J-Quants valuation indicators for a stock, newest first. symbol is the 4-digit code and matches the leading 4 characters of the 5-digit J-Quants code; from/to are inclusive. eps, fwd_eps, and bps are adjusted to the latest daily-bar share basis using later daily-bar adjustment factors. roe, fwd_roe, per, fwd_per, pbr, and mkt_cap are unchanged. roe and fwd_roe are decimal ratios, not percentages. mkt_cap is in millions of yen. Indicators J-Quants cannot calculate are null.",
        annotations(read_only_hint = true)
    )]
    async fn read_valuation(
        &self,
        Parameters(params): Parameters<ReadValuationParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<ReadValuationResult>, McpError> {
        let scope = self.strategy_scope_from_ctx(&ctx).await?;
        self.read_valuation_inner(scope, params).await.map(Json)
    }

    /// 銘柄の信用残 (信用取引週末残高/信用取引残高、日々公表信用取引残高) を返す
    #[tool(
        name = "read_margin",
        description = "Read a stock's margin trading balances: weekly (later daily) margin interest balances (margin_interest) newest first, tagged with the 5-digit J-Quants code and iss_type (1=margin-eligible, 2=loan-eligible, 3=other), plus daily-published margin balances (margin_alert, only for stocks the exchange has designated for daily publication — absence from this list does not mean a zero balance) with pub_reason flags and tse_mrgn_reg_cls. When the same application date has multiple corrections, only the one with the latest publication date is returned. symbol is the 4-digit code (matched against the 5-digit J-Quants code by its leading 4 characters); from/to filter by date (inclusive) and default to no bound.",
        annotations(read_only_hint = true)
    )]
    async fn read_margin(
        &self,
        Parameters(params): Parameters<ReadMarginParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<Json<ReadMarginResult>, McpError> {
        let scope = self.strategy_scope_from_ctx(&ctx).await?;
        self.read_margin_inner(scope, params).await.map(Json)
    }
}

fn tavily_call_identity(
    context: &RequestContext<RoleServer>,
    strategy_id: uuid::Uuid,
    tool_name: &str,
    arguments: serde_json::Value,
) -> Result<(String, String), McpError> {
    let call_id = tavily_call_id(strategy_id, execution_id_from_ctx(context), &context.id);
    let fingerprint = super::execution_budget_router::request_fingerprint(&serde_json::json!({
        "name": tool_name,
        "arguments": arguments,
    }))?;
    Ok((call_id, fingerprint))
}

fn tavily_call_id(
    strategy_id: uuid::Uuid,
    execution_id: Option<String>,
    request_id: &impl std::fmt::Display,
) -> String {
    match execution_id {
        Some(execution_id) => format!("{execution_id}:{request_id}"),
        None => format!("direct:{strategy_id}:{}", uuid::Uuid::new_v4()),
    }
}

impl StrategyServer {
    pub(super) fn tool_router() -> ToolRouter<Self> {
        Self::base_tool_router()
            + Self::stock_groups_tool_router()
            + Self::strategy_earnings_targets_tool_router()
            + Self::calendar_tool_router()
            + Self::movers_tool_router()
            + Self::saved_screens_tool_router()
            + Self::screener_tool_router()
            + Self::stock_registration_tool_router()
            + Self::predictions_tool_router()
            + Self::paper_trade_tool_router()
            + Self::news_tool_router()
            + Self::documents_tool_router()
            + Self::widget_tool_router()
            + Self::execution_payload_tool_router()
            + Self::graph_execution_tool_router()
    }

    /// tool 一覧を (name, description) で返す。`#[tool(...)]` の登録情報をそのまま使うので、
    /// tool を追加してもここを手で更新する必要はない。
    pub fn list_tool_summaries() -> Vec<(String, Option<String>)> {
        Self::tool_router()
            .list_all()
            .into_iter()
            .map(|tool| {
                (
                    tool.name.into_owned(),
                    tool.description.map(Cow::into_owned),
                )
            })
            .collect()
    }
}

#[tool_handler]
impl ServerHandler for StrategyServer {
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        self.call_tool_with_execution_budget(request, context).await
    }

    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build()).with_server_info(
            Implementation::new("t-rader-strategy", env!("CARGO_PKG_VERSION")),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::StrategyServer;

    fn assert_no_boolean_property_schemas(tool: &rmcp::model::Tool) {
        fn walk(value: &serde_json::Value, path: &str) {
            let serde_json::Value::Object(obj) = value else {
                return;
            };
            if let Some(serde_json::Value::Object(properties)) = obj.get("properties") {
                for (key, prop_schema) in properties {
                    assert!(
                        !prop_schema.is_boolean(),
                        "{path}.properties.{key} is a bare JSON boolean schema; MCP clients reject \
                         this, use a concrete object type or #[schemars(schema_with = ...)] instead"
                    );
                }
            }
            for (key, child) in obj {
                walk(child, &format!("{path}.{key}"));
            }
        }

        walk(
            &serde_json::Value::Object(tool.input_schema.as_ref().clone()),
            &format!("{}.inputSchema", tool.name),
        );
        if let Some(output_schema) = &tool.output_schema {
            walk(
                &serde_json::Value::Object(output_schema.as_ref().clone()),
                &format!("{}.outputSchema", tool.name),
            );
        }
    }

    #[test]
    fn read_only_hint_matches_read_write_split() {
        let read_only_hints: std::collections::BTreeMap<String, Option<bool>> =
            StrategyServer::tool_router()
                .list_all()
                .into_iter()
                .map(|tool| {
                    (
                        tool.name.into_owned(),
                        tool.annotations
                            .and_then(|annotations| annotations.read_only_hint),
                    )
                })
                .collect();

        assert_eq!(
            read_only_hints,
            [
                ("add_earnings_target", None),
                ("add_ref_terms", None),
                ("add_stock_to_group", None),
                ("capture_dataset", None),
                ("check_buyable_qty", Some(true)),
                ("create_annotation", None),
                ("create_stock_group", None),
                ("eval_indicator", None),
                ("eval_python", None),
                ("execute_operation", None),
                ("get_news_content", Some(true)),
                ("get_document_chunk", Some(true)),
                ("list_earnings_targets", Some(true)),
                ("list_note_kinds", Some(true)),
                ("list_group_movers", Some(true)),
                ("list_movers", Some(true)),
                ("list_notes", Some(true)),
                ("list_saved_screens", Some(true)),
                ("list_predictions", Some(true)),
                ("list_stock_group_members", Some(true)),
                ("query_data", Some(true)),
                ("query_widget", Some(true)),
                ("query_youtube", Some(true)),
                ("place_paper_order", None),
                ("read_annotations", Some(true)),
                ("read_calendar", Some(true)),
                ("read_comments", Some(true)),
                ("read_execution_payload", Some(true)),
                ("read_fin_summary", Some(true)),
                ("read_macro_indicator", Some(true)),
                ("read_margin", Some(true)),
                ("read_note", Some(true)),
                ("read_page", Some(true)),
                ("read_portfolio", Some(true)),
                ("read_paper_portfolio", Some(true)),
                ("read_paper_stats", Some(true)),
                ("read_prediction_stats", Some(true)),
                ("read_sector_short_ratio", Some(true)),
                ("read_shareholding_structure", Some(true)),
                ("read_task_execution_snapshot", Some(true)),
                ("read_short_sale_reports", Some(true)),
                ("read_trades", Some(true)),
                ("read_valuation", Some(true)),
                ("record_prediction", None),
                ("register_stock", None),
                ("remove_earnings_target", None),
                ("remove_ref_terms", None),
                ("remove_stock_from_group", None),
                ("reply_comment", None),
                ("resolve_comment", None),
                ("search_news", Some(true)),
                ("search_documents", Some(true)),
                ("screen_stocks", Some(true)),
                ("search_refs", Some(true)),
                ("search_web", Some(true)),
                ("update_stock_group", None),
                ("write_note", None),
            ]
            .into_iter()
            .map(|(name, hint)| (name.to_string(), hint))
            .collect(),
        );
    }

    #[test]
    fn tool_schemas_have_no_boolean_property_schemas() {
        for tool in StrategyServer::tool_router().list_all() {
            assert_no_boolean_property_schemas(&tool);
        }
    }
}
