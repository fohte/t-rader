# Deployment

t-rader-backend は Kubernetes クラスタに配備する。backend Deployment は `--run-mode api` で HTTP / MCP API のみを起動する。定期ジョブは Kubernetes CronJob が `--run-job <job-name> --skip-migration` を実行し、単発で終了する。時刻起点の trigger は `CRON_TRIGGER_TIMER_ENABLED=true` の API timer が評価し、webhook と即時 dispatch も API が処理する。LLM 実行は t-rader-agent (別 Deployment) に委譲する。本ドキュメントは backend を任意の Kubernetes クラスタで動かすために必要な要件を記述する。

## Service と接続経路

- API は port `3000` を listen する (`BACKEND_PORT` で変更可)。API を起動する Deployment は `--run-mode api` を指定する。`--skip-migration` を付ける場合は、API と CronJob の起動前に DB migration を別途適用する。CronJob は同じ backend bin を `--run-job <job-name> --skip-migration` で起動する。
- frontend Pod 内 nginx が `/api` を backend Service にリバースプロキシし、SPA から見て同一オリジン構成にする (frontend の Dockerfile と `nginx.conf.template` 参照)。
- MCP クライアントは MCP path (`/mcp/strategy`, `/mcp/mgmt`) を叩く。戦略 Agent は in-cluster Service DNS 経由、管理 MCP の外部コントロールプレーンクライアントは Ingress/Tunnel 経由の公開ホスト名を叩くことが多い。いずれの場合も、クライアントが実際に送る `Host` ヘッダの値を `MCP_ALLOWED_HOSTS` に追加しないと `rmcp` の DNS rebinding 保護で 403 になる ([`docs/mcp.md`](./mcp.md))。
- backend Service への外部からの経路は環境に応じて構成する (例: `/mcp/mgmt` のみ Ingress/Tunnel で外部公開し、他は frontend 経由に閉じる)。`MCP_ALLOWED_HOSTS` は DNS rebinding 対策の `Host` ヘッダ allowlist であり認証機構ではないため、外部公開時は Ingress/Tunnel 側で別途認証を課すこと ([`docs/mcp.md`](./mcp.md) の管理 MCP 節を参照)。

## 環境変数

| 区分                                     | 変数                                                 | 意味                                                                                                                                                      | 未設定時の挙動                                                                                                                                          |
| ---------------------------------------- | ---------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 必須                                     | `DATABASE_URL`                                       | PostgreSQL 接続 URL。migration とアプリケーションの DB アクセスに使う                                                                                     | 起動失敗                                                                                                                                                |
| 必須                                     | `REDIS_URL`                                          | 共有 rate limit に使う Redis 接続 URL。`DATA_PROVIDER` の値によらず必要                                                                                   | 起動失敗                                                                                                                                                |
| 任意                                     | `SENTRY_DSN`                                         | Sentry 通知を有効にする場合の送信先 DSN                                                                                                                   | 未設定または空文字なら Sentry を無効化                                                                                                                  |
| 条件付き                                 | `SENTRY_ENVIRONMENT`                                 | Sentry event に付ける環境名。`SENTRY_DSN` を設定する場合は必須                                                                                            | DSN 未設定時は無視。DSN 設定時に未設定または空文字なら起動失敗                                                                                          |
| 任意                                     | `SENTRY_RELEASE`                                     | Sentry event に付ける release 識別子                                                                                                                      | 未設定なら release を付けない                                                                                                                           |
| 必須 (API)                               | `AGENT_WEBHOOK_TOKEN`                                | agent からの webhook 通知 (`POST /api/agent-tasks/notifications`) を認証する bearer token。agent 側の `BACKEND_WEBHOOK_TOKEN` と同じ値にすること          | API 起動失敗                                                                                                                                            |
| 必須 (production)                        | `TRADER_AGENT_API_URL`                               | t-rader-agent internal API の base URL (例: `http://t-rader-agent.t-rader/internal`)                                                                      | 起動失敗。`disabled` (dev 用 sentinel) を明示すると warning ログを出して agent task client を無効化して起動                                             |
| 条件付き                                 | `TRADER_AGENT_API_TOKEN`                             | `TRADER_AGENT_API_URL` が実 URL の場合に必要な bearer token (agent 側の `INTERNAL_API_TOKEN` と同じ値)                                                    | 起動失敗                                                                                                                                                |
| 必須 (API, in-cluster / 外部公開時)      | `MCP_ALLOWED_HOSTS`                                  | MCP server が受理する `Host` ヘッダの追加許可リスト (カンマ区切り)。in-cluster Service DNS 名に加え、`/mcp/mgmt` を外部公開する場合は公開ホスト名も含める | 該当する呼び出し元からの接続が 403 で弾かれる ([`docs/mcp.md`](./mcp.md))                                                                               |
| 任意 (API)                               | `KATA_EXEC_API_URL`                                  | Kata Containers exec Pod を起動するための kube-apiserver base URL。production では設定する                                                                | 未設定時は warning ログを出して `eval_python` tool が disabled になる                                                                                   |
| 任意                                     | `DATA_PROVIDER`                                      | 価格データ取得元の選択 (`jquants` / `ibkr` / `none`)。未設定なら `jquants` 扱い                                                                           | `jquants` で起動                                                                                                                                        |
| 条件付き                                 | `JQUANTS_API_KEY`                                    | `DATA_PROVIDER=jquants` 時に使用する J-Quants API キー。設定する場合は provider の選択にかかわらず `JQUANTS_PLAN` も必要                                  | 未設定なら DataProvider なしで起動 (`read_portfolio` / `check_buyable_qty` の現在値取得が動かない。`query_data` は DB 読み取りのみのため影響を受けない) |
| 条件付き                                 | `JQUANTS_PLAN`                                       | J-Quants の契約プラン (`free` / `light` / `standard` / `premium`)                                                                                         | API キー設定時に未設定または不正な値なら起動失敗。API キー未設定時は無視する                                                                            |
| 条件付き (CronJob)                       | `SEC_USER_AGENT`                                     | SEC の銘柄一覧を取得する User-Agent。SEC の fair access policy に従い、アプリ名と連絡先を設定する                                                         | 未設定時は SEC の銘柄一覧を取得できない                                                                                                                 |
| 条件付き (CronJob)                       | `ALPACA_API_KEY_ID` / `ALPACA_API_SECRET_KEY`        | Alpaca Market Data API のキー ID とシークレットキー                                                                                                       | どちらか未設定時は米国株データを取得できない                                                                                                            |
| 任意 (`us_stock_sip_bar_refetch`)        | `US_STOCK_SIP_REFETCH_MAX_SYMBOLS`                   | SIP 再取得ジョブ 1 回あたりの銘柄数上限。正の整数を指定する                                                                                               | 未設定時は全ての未完了銘柄を対象にする                                                                                                                  |
| 任意 (`us_stock_sip_bar_refetch`)        | `US_STOCK_SIP_REFETCH_MAX_ROWS_PER_HOUR`             | SIP 再取得ジョブの UTC 時間あたりの書き込み行数上限。`10000` 以上の整数を指定する                                                                         | `1000000` 行を上限にする                                                                                                                                |
| 任意 (`us_stock_minute_bars_downsample`) | `US_STOCK_MINUTE_BARS_DOWNSAMPLE_THROTTLING_ENABLED` | `true` で 1 回の実処理予算を 60 秒にし、銘柄別 transaction の実処理時間の 9 倍休止する。`false` では制限・休止を無効にする                                | 未設定時は制限・休止なし                                                                                                                                |
| 任意 (CronJob)                           | `FIRECRAWL_API_KEY`                                  | ニュース記事本文を取得する Firecrawl API キー                                                                                                             | 未設定時は本文を取得しない                                                                                                                              |
| 任意 (API)                               | `TAVILY_API_KEY`                                     | MCP の `search_web` / `read_page` tools が Tavily API を呼び出すための API キー                                                                           | 未設定でも backend は起動するが、`search_web` / `read_page` はエラーを返す                                                                              |
| 条件付き                                 | `IBKR_BASE_URL` 等                                   | `DATA_PROVIDER=ibkr` 時に Gateway 接続情報を設定                                                                                                          | デフォルト値で初期化を試行                                                                                                                              |
| 任意 (API)                               | `BACKEND_PORT`                                       | API の listen port                                                                                                                                        | `3000` で listen                                                                                                                                        |
| 任意 (API)                               | `CRON_TRIGGER_TIMER_ENABLED`                         | `true` で cron trigger を予定時刻に評価する API timer を起動する                                                                                          | timer は無効                                                                                                                                            |
| 任意                                     | `TRACE_URL_TEMPLATE`                                 | トレースビューアの URL テンプレート (`{trace_id}`/`{span_id}` プレースホルダ)。`GET /api/config` 経由で frontend に渡る                                   | トレースリンクを表示しない                                                                                                                              |

kata-exec の追加の任意変数 (`KATA_EXEC_NAMESPACE`, `KATA_EXEC_IMAGE`, `KATA_EXEC_TOKEN`, `KATA_EXEC_DEFAULT_TIMEOUT_SECS`, `KATA_EXEC_MAX_OUTPUT_BYTES` 等) は gateway crate (`backend/crates/gateways/kata-exec/`) を参照。in-cluster で動かす場合 token / CA は ServiceAccount のものを自動で読む。

## backend が要求する権限

backend ServiceAccount に以下の Role を付与する。namespace 名は backend 側で env (`KATA_EXEC_NAMESPACE`) で受け取るため任意。

### exec Pod 用 namespace

`eval_python` tool が exec Pod を per-execution で起動・回収するため以下が必要:

```yaml
apiVersion: rbac.authorization.k8s.io/v1
kind: Role
metadata:
  name: t-rader-kata-exec
  namespace: <KATA_EXEC_NAMESPACE>
rules:
  - apiGroups: ['']
    resources: ['pods']
    verbs: ['create', 'get', 'list', 'watch', 'delete']
  - apiGroups: ['']
    resources: ['pods/log']
    verbs: ['get']
  - apiGroups: ['']
    resources: ['pods/attach']
    verbs: ['create', 'get']
```

exec Pod は untrusted な LLM 生成コードを実行するため、以下を namespace 側で構成すること:

- `RuntimeClass` `kata` (microVM 等価の隔離 runtime) を当てる前提で backend が Pod spec を組み立てる。クラスタにこの RuntimeClass を登録すること
- NetworkPolicy で `<KATA_EXEC_NAMESPACE>` の egress と ingress を全 deny にする
- Pod Security Admission を `restricted` 相当に設定する

Pod spec 側の不変条件 (`automountServiceAccountToken: false`、`runAsNonRoot`、`readOnlyRootFilesystem`、`capabilities.drop: [ALL]`、`activeDeadlineSeconds`、CPU / memory / ephemeral-storage の limits) は backend が build_pod_manifest で固定する。

## マイグレーション

`--skip-migration` を指定しない場合、起動時に SeaORM の `Migrator::up` を実行する。`--migrate-only` は migration を実行して終了するため、API や CronJob の起動前に initContainer などから実行できる。`--skip-migration` を付けて起動する場合は、接続先 DB に必要な migration を事前に適用する。

## 定期ジョブの単発実行

`--run-job` は指定したジョブを 1 回実行して終了する。API server は起動しない。Kubernetes CronJob はこの形式で起動し、DB は事前に migration 済みにする。

```sh
backend --run-job <job-name> --skip-migration
```

`<job-name>` には次のいずれかを指定する。正常終了時は終了コード `0`、失敗時は非 `0` になる。

```text
alpha_vantage_calendar_ingest
boj_calendar_event_ingest
daily_bars_ingest
e_stat_calendar_ingest
earnings_schedule_ingest
ecb_calendar_event_ingest
shareholding_structure_ingest
eoddata_kospi_ingest
equity_master_ingest
fed_calendar_event_ingest
financial_summary_ingest
fred_ingest
fred_release_dates_ingest
margin_ingest
news_aggregation
news_content_fetch
paper_order_filling
prediction_grading
short_ratio_ingest
short_sale_report_ingest
strategy_task_reconcile
twse_index_ingest
us_stock_bars_ingest
us_stock_minute_bars_ingest
us_stock_minute_bars_downsample
us_stock_hourly_bars_ingest
us_stock_sip_bar_refetch
us_stock_master_ingest
valuation_ingest
```

CronJob の schedule と retry 設定は deployment manifest で管理する。本番構成では `Asia/Tokyo` を使い、`strategy_task_reconcile` と `news_aggregation` を毎時、`news_content_fetch` を 10 分ごとに実行する。未完了タスクの再開とイベントの dispatch / cleanup に `strategy_task_reconcile` が必要なため、必ず定期実行する。ニュース取得、外部データ取得、paper trade のジョブは利用する機能に応じて有効化し、外部データソースの更新時刻に合わせて schedule を設定する。
