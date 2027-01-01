# AGENTS.md

## Product

fohte が自分の投資分析のために作っている日本株の分析ツール。ポートフォリオと売買履歴を俯瞰する画面、戦略ごとに動く LLM エージェント、エージェントの提案を検証するペーパートレードで構成する。

### 分析の起点

分析はユーザーが始める場合 (人間起点) と、エージェントが始める場合 (LLM 起点) がある。ユーザーは売買の後や銘柄が気になったときに自分で調べ始める。エージェントはノートとアノテーションで提案し、ユーザーがそれをレビューする。

両方の起点が同じ画面を使う場合は、人間起点を優先する。エージェントのノートとアノテーションは、人間起点の画面から開ける位置に置く。

### 戦略

戦略は取引と投資可能額の区分であり、トリガーと実行の単位。ノートとアノテーションは戦略に属さない。各ノートとアノテーションには status、コメントスレッド、変更履歴が紐づく。status は approved / unread / rejected で、ノートバージョンに限り自動で置き換えられた状態 superseded を持つ。

リアルタイム性は重視せず、pull 型で「開いて読む」運用。通知サブシステムは永続的に持たない。

### public の道具と利用者定義の責務

public は分析の能力と実行契約 (データ取得・計算・検索・実行・保存・表示、認可・検証・上限) を提供する。利用者は投資判断基準、対象、語彙、計算・探索の選択・結合・順序と、その具体的な定義・入力・結果を決める。不足する道具は特定の使い方から分離して入出力と効果を定義し、最初の用途が一つでも public に追加できる。

利用者定義の標準管理元は DB とする。DB は設定だけでなく prompt、graph、skills、保存コードも管理する。保存形式と、それを動かす実行機構・運用環境が提供する能力は区別する。判断手順を public に固定して値だけ DB に置く構成は避け、投資判断の対象・条件・順序を固定して組み合わせる処理は利用者側に置く。

DB の実行環境に収まらない利用者固有の処理には、非公開実装も選択肢として認める。導入前に管理元、配布・実行方式、固定 revision、接続契約、権限、資源上限を設計して承認を得る。public は接続機構を提供し、DB は設定・参照・実行記録を持つ。この方針は任意 plugin や外部接続が実装済みであることを意味しない。

この責務境界はコード、テスト、fixture、story、docs、commit message、PR description など、公開物を追加・変更するときに適用する。検証例を追加・変更するときは手法を含まない合成例を使い、名前や値を架空にするだけで手法を秘匿できたとはみなさない。

### 産出物の型はコードレベルでは 2 種のみ

個別戦略の中身 (どんなセマンティック分類でノートを書いているか等) を public リポジトリに含めない方針を取る。そのためセマンティック型 (observation / signal / thesis / hypothesis 等) をソースコードにハードコードしない。コードが持つ物理コンテナは次の 2 種のみ:

- **Markdown ノート**: 自由テキスト
- **Annotation**: text + 構造データ (対象パネル、位置、種別キー等)

セマンティック分類はユーザー / LLM が DB 上のタグ / frontmatter で表現する。enum / テーブル / API レスポンス型に observation や signal 等のラベルを直接定義しないこと。

### プロダクトで使用する LLM モデル名をリポジトリに書かない

上記と同じ理由 (public リポジトリで個別戦略の中身を秘匿する方針) から、プロダクトで実際に使用する LLM モデル名をコード、テスト、fixture、ドキュメント、commit message、PR description に書かないこと。コーディング agent の commit に自動で付く `Co-authored-by` trailer はこの規則の対象外とし、AI 作業の attribution としてモデル名を記録する。

フェーズごとのモデル割り当てと timeout は DB の `agent_config.agent_graph` (YAML) で設定する。backend (`put_agent_graph`, `backend/crates/entrypoints/frontend-api/src/handlers/agent_config.rs`) は YAML の形式と timeout_minutes の範囲 (1 から 360) を検証し、巡回全体の deadline に top-level の timeout_minutes を使う (未指定時は 15 分)。phase の timeout_minutes は backend では保存と範囲検証までを行い、実行時の打ち切りは agent 側で行う。モデル名は backend が解釈せず、agent (`createChatModel`, `agent/src/strategy-agent/strategy-agent.ts`) も設定値をそのまま渡す。コードに実モデル名を直接書かず、テストや story で名前が必要な場合も実在しない架空のモデル名を使うこと。

### 一級参照型は 3 種、umbrella なし

ノートや分析カードから参照される一級型はこの 3 種のみ。それぞれ独立した id 体系で別テーブルにする (umbrella エンティティを作らない):

| kind        | 例                     |
| ----------- | ---------------------- |
| `stock`     | `demo-code`            |
| `indicator` | `demo-indicator`       |
| `group`     | `demo-axis/demo-group` |

横断検索は UNION クエリで対応する。

### Markdown 内リンクは prefix 必須

ノート / コメント / アノテーションの markdown 本文で参照型を指す内部リンクは prefix 付きにすること。prefix なしの `[[demo-code]]` は許容しない。

外国株の `stock.id` は ISO 3166-1 alpha-2 の割り当て済み国コードとコードを `国:コード` で連結する。`JP` は使わず、日本株は接頭辞なしの既存 ID を使う ([ISO 3166](https://www.iso.org/iso-3166-country-codes.html))。コードには大文字英字、数字、`-` を使う。

```text
[[stock:demo-code]]
[[stock:US:DEMO-A]]
[[stock:KR:QZ9012]]
[[indicator:demo-indicator]]
[[group:demo-axis/demo-group]]
```

### 既存実装との関係

ローソク足チャート (Lightweight Charts)、データプロバイダー抽象化は既存資産。戦略をまたぐ画面 (ポートフォリオ、売買履歴、銘柄) は戦略に従属させない。

設計の全体像と決定事項 (LLM ランタイム、MCP tool 設計、データソース段階導入、サンドボックス方針、取引履歴、リポジトリ戦略等) はリポ外で別途管理している。コード変更や PR でその文脈が必要な場合はユーザーに参照を求めること。

## Bash commands

```bash
# DB 起動 (全 worktree 共有、1 回だけ起動すればよい)
mise run db:up

# バックエンド (ローカル)
cd backend && cargo run -p backend
cd backend && cargo test
cd backend && cargo clippy -- -D warnings

# マイグレーション追加
cd backend/migration && cargo run -- generate <name>

# エンティティ再生成 (マイグレーション変更後に実行)
DATABASE_URL=... bash backend/scripts/generate-entities.sh

# フロントエンド
cd frontend && pnpm dev             # Vite 開発サーバー
cd frontend && pnpm test            # 型チェック + unit テスト
cd frontend && pnpm storybook       # Storybook 開発サーバー (http://localhost:6006)
cd frontend && pnpm storybook:build # Storybook 静的ビルド

# エージェント (A2A server)
cd agent && pnpm dev  # tsx watch でローカル直接起動
cd agent && pnpm test # 型チェック + unit テスト (DB 統合テストは TEST_DATABASE_URL 未設定時は自動 skip)
```

## Migrations

- マイグレーションファイルは手動で作成しない。必ず `cd backend/migration && cargo run -- generate <name>` でファイルを生成してから up/down を実装すること
- ファイル名のタイムスタンプは CLI が自動付与する。`DeriveMigrationName` でファイル名からマイグレーション名を自動導出する
- `src/` 直下のマイグレーションファイルはファイル名順に自動登録されるため、追加時に `lib.rs` は編集しない
- SeaQuery DSL でテーブル操作を記述するが、TimescaleDB 固有の SQL は `execute_unprepared` で raw SQL を使う
- 初期スキーマなど論理的にまとまる変更は 1 ファイルにまとめる。不必要にファイルを分割しない

## Entities

- `backend/crates/gateways/postgres/src/entities/` 配下のファイルは `sea-orm-cli generate entity` で自動生成される。**手動編集禁止**
- スキーマ変更後は `bash backend/scripts/generate-entities.sh` を実行して再生成し、差分をコミットすること
- CI の `check-entity-sync` ジョブで DB スキーマとエンティティの整合性を自動検証する
- カスタムコード (将来的な `ActiveModelBehavior` 等) が必要な場合は `*_ext.rs` に分離すること

## DB schema docs

- backend と agent の DB schema docs は `mise run db:doc` で再生成する
- テーブルやカラムを追加するときは、対応するパッケージの `.tbls.yml` に説明を追加する (`id`、`created_at`、`updated_at` は除外対象)
- CI はスキーマ関連の変更がある PR で `backend/docs/db/` と `agent/docs/db/` を再生成し、自動コミットする
- 生成には開発 DB ではなく、migration を適用した使い捨て DB を使う

## 環境変数

- `.env` (git 管理) にローカル開発用のデフォルト値を定義している
- `.env.local` (git 管理外) で個人の環境に合わせた上書きが可能
- 各 DB package の `.mise.toml` が `DATABASE_URL` と `TEST_DATABASE_URL` を `scripts/db-url <package> <dev|test>` から解決し、`.env` → `.env.local` の順に読み込む。`.env.local` で値を上書きできる

## DB 接続

- DB と Redis は `mise run db:up` で起動する。設定は `compose.yaml` と `compose.override.yaml` にあり、全 worktree で共有する
- backend と agent の dev / test DB は `mise run db:up` が作成する。DB 名は `t_rader_backend_dev` / `t_rader_backend_test` と `t_rader_agent_dev` / `t_rader_agent_test`
- 各 package の `.mise.toml` が `DATABASE_URL` と `TEST_DATABASE_URL` を設定する。ホストポートは mise が `scripts/db-url` と `scripts/redis-url` で実行ごとに解決する
- `cargo run` や `pnpm dev` を package のディレクトリで実行すると、その package 用の `DATABASE_URL` が使われる

## Warnings

- SeaORM は実行時に SQL を構築するため、Docker ビルド時の DB 接続は不要 (旧 `SQLX_OFFLINE` は廃止済み)
- clippy で `unwrap_used`, `expect_used`, `panic` が deny。本番コードでは `?` と `map_err` を使うこと

### Query performance checks

- `query-perf` が失敗した場合は SQL を修正する。5 秒の閾値を上げたり、除外リストに追加して回避したりしないこと

## Code organization rules

### Backend architecture

backend の Rust crate に handler / MCP / service を追加・変更するとき、または crate の依存関係や境界の責務を変更するときは [`docs/backend-architecture.md`](./docs/backend-architecture.md) の crate 構成、依存規則、境界の責務に従うこと。

### Split files before they grow past ~500 lines of production code

When a change would push a file's non-test code past ~500 lines, split it along responsibility seams before adding more. Keep external import paths unchanged by keeping the entrypoint file in place and re-exporting the pieces you split out into new files (e.g. `foo.rs` gains a `foo/` directory for its submodules, `index.ts` re-exports from the new files). Tests move together with the code they verify.

Prefer creating a new focused file over appending to the largest existing one.

### テストや story のためだけに export しない

テストや story は、production のコードと同じ公開 API を通して対象を使う。内部の関数・定数・型をテストのためだけに export しない。単体でテストしたいロジックは別モジュールに切り出して production もそこから import し、story で描画する View は container とは別のファイルに置く。

`knip --production` がこの違反を検出する。指摘を `@internal` / `@public` タグや knip の `ignore` 系の設定で隠さない。

## Error handling rules

### Return a `Result` instead of throwing

`errorHandling` in `eslint.config.js` bans `throw`/`try-catch` in production code and requires every returned `Result` to be consumed (`no-restricted-syntax`, `neverthrow/must-use-result` in `@fohte/eslint-config`). Return a `Result`/`ResultAsync` from [neverthrow](https://github.com/supermacro/neverthrow) instead (add it as a dependency first if this package doesn't have it yet):

```ts
// bad: throws
function parseConfig(raw: string): Config {
  if (!isValid(raw)) throw new Error('invalid config')
  return JSON.parse(raw)
}

// good: returns a Result
function parseConfig(raw: string): Result<Config, ConfigError> {
  if (!isValid(raw)) return err(new ConfigError('invalid config'))
  return ok(JSON.parse(raw))
}
```

Use `ResultAsync.fromPromise()` or `Result.fromThrowable()` to interop with a throwing API without a local try/catch. If the throw-based contract genuinely can't be wrapped that way, define a package-local base error and subclass it for the boundary:

```ts
abstract class BoundaryError extends Error {
  constructor(message: string, cause: unknown) {
    super(message, { cause })
    this.name = new.target.name
  }
}

class DataSourceBoundaryError extends BoundaryError {}
```

When `error_tracking` or `is_web_app` is enabled, call `captureWithFingerprint` from `@fohte/service-kit/observability` immediately before rethrowing to give the error a stable Sentry fingerprint.

Catch the exception, wrap it in the boundary-specific subclass, and rethrow it — `no-restricted-syntax` bans `try`/`throw` as separate selectors, so both the `try` and the `throw` need their own `eslint-disable-next-line no-restricted-syntax` comment explaining why.

## Sentry request error reporting

### Node.js

Register the framework's shared error handler (for Hono, `app.onError`) and call `captureWithFingerprint(error, ['api.unhandled-error', '{{ default }}'], ...)` there for unexpected request errors that become 5xx responses. Do not send expected 4xx errors.

## Designer-led UI changes

If `~/ghq/github.com/fohte/designs` is not cloned, treat this repository as having no designer; otherwise, fetch its latest refs and check whether its directory exists in `origin/HEAD`:
`git -C ~/ghq/github.com/fohte/designs fetch --quiet origin || true`
`git -C ~/ghq/github.com/fohte/designs ls-tree -d --name-only origin/HEAD "t-rader/"`

If the fetch fails, continue with the existing `origin/HEAD`; if `ls-tree` fails, treat designer status as unknown, stop UI implementation, and report the error.

In repositories with a designer, do not implement a change that affects anything visible on screen (copy, keyboard guidance, input or button shapes, layout, colors, or status indicators) until the corresponding artboard is merged in `fohte/designs`. Match the implementation to the artboard in `t-rader/<app>/screens/project/`. If the post-change screen is not shown in a merged artboard, stop implementation and have the design prepared first.

## Storybook

### Write a story for every presentational component

Every presentational component under `src/components/` should have a co-located `.stories.tsx` file matching the component's filename (e.g. `src/components/card.tsx` pairs with `src/components/card.stories.tsx`). If a source file exports multiple components, give each one its own `<component-name>.stories.tsx` file instead of matching the source filename. Write one story per meaningful state/variant of the component.

### Give each story a descriptive `name`

Write a short, natural-language sentence describing the rendered state, including the detail that distinguishes it from sibling stories. Splitting the story's export name into words (e.g. `open editor shows next preview`) does not describe the state as a sentence; write something like `the editor shows the next preview` instead. The `name` is displayed in Storybook.

### Extract route-inline UI that has its own appearance or state

Stories are the only thing the `vrt` CI check renders and screenshots. A route file is never rendered by a story, so UI written inline in a route — a `<select>`, a checkbox, a column header, an empty state, a full-screen loading/not-found view — has no visual-regression coverage even when the rule above (every presentational component under `src/components/` has a story) is fully satisfied.

Keep in the route file: data fetching, URL parameter handling, and composing already-extracted, already-storied components into the screen layout. Extract into `src/components/` (with a story) anything that has its own visual appearance or state, even a few lines of JSX, since a story is the only way it gets checked for a visual regression.

### A story is a prop-driven visual state, not a behavior test

A story's args fully determine what renders; the story never clicks, types, or otherwise interacts to reach that state. `fohte/no-play-in-stories` (`@fohte/eslint-config`) rejects a `play` function on a story or its `meta`, and rejects `parameters.screenshot.skip`, because the `vrt` check screenshots every story as rendered — an interaction-driven story produces whatever the `play` function happens to leave on screen at screenshot time, not a stable state.

For a state that would otherwise take interaction to reach — an open menu/popover/dialog, a field mid-edit — expose it through props (e.g. `open`/`defaultOpen`) instead of driving it with a `play` function, adding the prop or extracting a presentational subcomponent into a separate file if the component doesn't already support it. Test the interaction itself (click, type, assert) in a co-located `.test.tsx` file, not in a story.

### Prefer Storybook over manual browser checks

When you need to check how a component looks in a given state, write or update its story and verify it with `cd frontend && pnpm run storybook:screenshot -- --changed origin/main` (swap `origin/main` for this repo's default branch if it differs) instead of starting a dev server and driving a browser manually. Dropping the ref limits `--changed` to staged/unstaged files only, so it silently runs nothing once the change is committed. The `vrt` CI check already renders and diffs every story on every PR, so this scoped run is enough — running the full `storybook:screenshot` suite instead keeps a headless Chromium instance (a multi-process browser, not a single lightweight process) busy per worker for as long as it takes to get through every story, competing with any other concurrent session or worktree for the same machine's CPU and memory.

## Story のルーターコンテキスト

TanStack Router に依存する component (`useRouter()` 等を呼ぶもの) の story では、`#storybook/story-router` の `createStoryRouter` でルーターコンテキストを提供すること。

## Visual Regression Testing (VRT)

### Understand why the `vrt` check fails

The `vrt` CI check renders Storybook stories to screenshots and compares them against the `main` baseline with reg-suit. A failure ("Visual differences detected") means the pixel diff exceeded reg-suit's `matchingThreshold`, not that something is broken — open the custom VRT report linked from the PR and compare the actual/expected/diff images to judge whether the change is intentional.

The `vrt` check captures each story at desktop (1280x800) and mobile (375x667) widths. Add the `mobile-only` tag to a story that should not be captured at desktop width, or `desktop-only` to one that should not be captured at mobile width.

### Never add the `vrt-approved` label yourself

The `vrt-approval` workflow treats the `vrt-approved` label as confirmation that a human reviewed the diff images and approved them. Only a human can make that visual judgment, so after inspecting the diff, ask the user to review it and add the label themselves — do not add it yourself even if the diff looks correct.

## Test code rules

### Assert on the whole output with a single equality check

Treat each test as a spec: build the expected output as one literal value (object, struct, JSON, array, etc.) and compare it to the actual output with a single equality assertion. Do not split the assertion into per-field checks, and do not use partial matchers (substring contains, `toContain`, `toMatchObject`, prefix/suffix checks, regex-on-substring, etc.). Partial matches silently ignore unexpected fields and extra elements, so the test stops working as a spec the moment the shape of the output changes.

```ts
// bad: picks fields one by one — silent on any new/changed field
const ev = run()
expect(ev.path).toBe('/a')
expect(ev.event).toBe('ok')
expect(ev.message).toContain('done')

// good: one literal, one equality — any drift in shape fails the test
expect(run()).toEqual({
  path: '/a',
  event: 'ok',
  message: 'done',
})
```

```rust
// bad
let ev = run();
assert_eq!(ev["path"], "/a");
assert_eq!(ev["event"], "ok");
assert!(ev["message"].as_str().unwrap().contains("done"));

// good
assert_eq!(
    run(),
    json!({
        "path": "/a",
        "event": "ok",
        "message": "done",
    }),
);
```

For dynamic fields (timestamps, UUIDs, random IDs), normalize them in a helper before the comparison (e.g. replace with a fixed placeholder) so the full output can still be asserted in one equality check. Do not weaken the assertion to dodge the dynamic value.

The `no-assert-contains` ast-grep rule rejects `assert!(x.contains(...))` at the expression level; this guideline is the broader principle that the rule is one instance of.

### Parameterize similar test cases with rstest

Do not write multiple test functions that differ only in input/expected values. Use `#[rstest]` with `#[case]`.

```rust
// bad: separate functions per case
#[test]
fn test_parse_empty() { assert_eq!(parse(""), None); }
#[test]
fn test_parse_valid() { assert_eq!(parse("hello"), Some("hello")); }

// good: parameterized
#[rstest]
#[case::empty("", None)]
#[case::valid("hello", Some("hello"))]
fn test_parse(#[case] input: &str, #[case] expected: Option<&str>) {
    assert_eq!(parse(input), expected);
}
```

### Always name `#[case]` variants

Use `#[case::descriptive_name(...)]`, not bare `#[case(...)]`. Named cases identify failures without inspecting values.

### Use `#[fixture]` for shared test setup

Do not repeat the same setup code across tests. Extract into `#[fixture]`.

```rust
// bad: duplicated setup
#[rstest]
fn test_a() { let repo = make_repo(); /* ... */ }
#[rstest]
fn test_b() { let repo = make_repo(); /* ... */ }

// good: fixture injection
#[fixture]
fn repo() -> Repo { make_repo() }
#[rstest]
fn test_a(repo: Repo) { /* ... */ }
```

### Use `indoc!` for multiline string literals in tests

Do not embed `\n` in string literals. Use `indoc!` for readability.

### Extract repeated assertions into helper functions

If the same assertion chain appears in 3+ tests, extract it into a helper.

### Do not write tests that only verify test helpers

Tests must verify production code. Tests that only assert on test helpers, fixtures, or mocks are unnecessary. Remove them.
