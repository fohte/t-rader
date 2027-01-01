//! 戦略実行 MCP の各 tool が交換する入出力スキーマ。
//!
//! ここでは型定義のみを置く。
//! ビジネスロジックは `notes` / `annotations` / `data` 配下に分かれている。

use chrono::{DateTime, FixedOffset, NaiveDate};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

use super::graph_dto::GraphDef;
use super::serde_helpers::deserialize_nullable_option;

mod annotations;
mod documents;
mod financials;
mod group_movers;
mod list_movers;
mod news;
mod paper_trade;
mod portfolio;
mod query_data;
mod saved_screen;
mod screen_stocks;
mod widget;
pub use annotations::*;
pub use documents::*;
pub use financials::*;
pub use group_movers::*;
pub use list_movers::*;
pub use news::*;
pub use paper_trade::*;
pub use portfolio::*;
pub use query_data::*;
pub use saved_screen::*;
pub use screen_stocks::*;
pub use widget::*;

fn any_json_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    serde_json::Map::new().into()
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WriteNoteParams {
    /// 与えられたら既存ノートを更新する。省略時は新規作成する。
    pub note_id: Option<Uuid>,
    pub title: Option<String>,
    /// `[[note:<uuid>]]` はリンク元バージョンを作成した時点の現行バージョンに固定する。
    /// `@current` を付けると以降の現行バージョンに追従する。
    pub body_md: Option<String>,
    /// 新規作成時の種別。既存ノートの種別は変更できない。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_nullable_option"
    )]
    pub kind: Option<Option<String>>,
    /// 承認必須種別の 2 件目以降で必須となる変更理由。
    pub change_reason: Option<String>,
    pub frontmatter_json: Option<serde_json::Map<String, serde_json::Value>>,
    /// ノートに埋め込む図の定義。指定すると既存の図を配列ごと置き換える
    /// (id 単位の部分更新はできない)。省略時は既存の図を変更しない。
    /// 関係・因果・分岐・手順は文章で列挙せず、図で示す。図と同じ内容を本文で繰り返さず、
    /// 本文には判断・理由・数値の出所など、図にできない情報を書く。
    /// 各要素の `id` を本文中で `[[graph:<id>]]` として参照すること。
    /// 図トークンは空行で区切られたブロック内に単独で置くこと。
    /// `value` (ノード/エッジのサイズ) を指定する場合は出典を示す `cite` も必須。
    pub graphs: Option<Vec<GraphDef>>,
    /// 本文または図のノード/エッジラベルの警告を残す場合に、警告 ID と理由を指定する。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warning_dispositions: Vec<WriteNoteWarningDisposition>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WriteNoteWarningDisposition {
    pub id: String,
    pub reason: String,
}

#[cfg_attr(test, derive(serde::Deserialize))]
#[derive(Debug, Clone, Serialize, JsonSchema, PartialEq, Eq)]
pub struct WriteNoteWarning {
    pub id: String,
    pub message: String,
}

#[cfg_attr(test, derive(serde::Deserialize))]
#[derive(Debug, Serialize, JsonSchema, PartialEq, Eq)]
pub struct WriteNoteResult {
    pub note_id: Uuid,
    pub created: bool,
    pub warnings: Vec<WriteNoteWarning>,
    pub diagnostics: Vec<WriteNoteDiagnostic>,
}

#[derive(Debug, Clone, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(serde::Deserialize))]
pub enum WriteNoteDiagnosticSeverity {
    Warning,
    Error,
}

#[derive(Debug, Clone, Serialize, JsonSchema, PartialEq, Eq)]
#[cfg_attr(test, derive(serde::Deserialize))]
pub struct WriteNoteRange {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Serialize, JsonSchema, PartialEq, Eq)]
#[cfg_attr(test, derive(serde::Deserialize))]
pub struct WriteNoteTextEdit {
    pub range: WriteNoteRange,
    pub replacement: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema, PartialEq, Eq)]
#[cfg_attr(test, derive(serde::Deserialize))]
pub struct WriteNoteDiagnostic {
    pub rule_id: String,
    pub id: String,
    pub severity: WriteNoteDiagnosticSeverity,
    pub range: WriteNoteRange,
    pub message: String,
    pub fix: Option<WriteNoteTextEdit>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ReadNoteParams {
    pub note_id: Uuid,
    /// 省略時は現行バージョンを読み、現行がなければ最新のバージョンを読む。
    pub version_id: Option<Uuid>,
}

#[cfg_attr(test, derive(serde::Deserialize))]
#[derive(Debug, Serialize, JsonSchema, PartialEq, Eq)]
pub struct NoteLinkDto {
    /// 参照先ノート ID。
    pub to_note_id: Uuid,
    /// 固定したバージョン ID。null の場合は参照先ノートの現行バージョンに追従する。
    pub to_version_id: Option<Uuid>,
}

#[cfg_attr(test, derive(serde::Deserialize))]
#[derive(Debug, Serialize, JsonSchema, PartialEq)]
pub struct NoteDto {
    pub note_id: Uuid,
    /// 本文が属するバージョン ID。`read_comments` をこのバージョンで絞り込むときに使う。
    pub version_id: Uuid,
    /// ノート内のバージョン番号。
    pub version_no: i32,
    pub title: String,
    /// `list_notes` で `include_body: false` を指定したときのみ省略される (null)。
    /// `read_note` の結果では常に値を含む
    pub body_md: Option<String>,
    /// `read_note` の結果でのみ含まれる、確認したバージョンへの Markdown リンク。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body_reference: Option<String>,
    pub frontmatter_json: serde_json::Map<String, serde_json::Value>,
    pub tags: Vec<String>,
    pub kind: Option<String>,
    pub status: String,
    pub created_by_kind: String,
    pub created_at: DateTime<FixedOffset>,
    pub updated_at: DateTime<FixedOffset>,
    pub graphs: Vec<GraphDef>,
    /// `read_note` の結果でのみ含まれる、このバージョンから出るリンク。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub links: Option<Vec<NoteLinkDto>>,
}

#[cfg_attr(test, derive(serde::Deserialize))]
#[derive(Debug, Serialize, JsonSchema, PartialEq, Eq)]
pub struct NoteKindDto {
    pub key: String,
    pub display_name: String,
    pub requires_approval: bool,
    pub description: Option<String>,
    pub sort_order: i32,
}

#[cfg_attr(test, derive(serde::Deserialize))]
#[derive(Debug, Serialize, JsonSchema, PartialEq, Eq)]
pub struct ListNoteKindsResult {
    pub note_kinds: Vec<NoteKindDto>,
}

#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct ListNotesParams {
    pub limit: Option<u32>,
    /// 指定した note_kind のノートだけを返す
    pub kind: Option<String>,
    /// `kind:id` の形式で参照先にリンクしたノートだけを返す。stock を指定すると所属するすべての group へのリンクも含む。
    #[serde(rename = "ref")]
    pub r#ref: Option<String>,
    /// "approved" / "unread" / "rejected" のいずれかで絞り込む。省略時は全 status
    pub status: Option<String>,
    /// この時刻以降 (inclusive) に更新されたノートのみ返す。省略時は下限なし
    pub updated_after: Option<DateTime<FixedOffset>>,
    /// false を指定すると body_md を省略し、レスポンスサイズを抑える。省略時は true (本文を含む)
    pub include_body: Option<bool>,
    /// true を指定すると現行バージョンがないノートも返す。最新バージョンを使用する
    pub include_pending: Option<bool>,
    /// `frontmatter_json.tags` に完全一致するタグを持つノートだけを返す。
    pub tag: Option<String>,
}

#[cfg_attr(test, derive(serde::Deserialize))]
#[derive(Debug, Serialize, JsonSchema, PartialEq)]
pub struct ListNotesResult {
    pub notes: Vec<NoteDto>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ReadCommentsParams {
    /// "note_version" | "annotation"
    pub target_kind: Option<String>,
    pub target_id: Option<Uuid>,
    /// true/false で絞り込み。target 省略時は未解決のみ
    pub resolved: Option<bool>,
}

#[cfg_attr(test, derive(Clone, serde::Deserialize))]
#[derive(Debug, Serialize, JsonSchema, PartialEq, Eq)]
pub struct CommentDto {
    pub comment_id: Uuid,
    pub target_kind: String,
    pub target_id: Uuid,
    /// 返信先コメント。スレッドの起点なら null。
    pub parent_id: Option<Uuid>,
    pub body: String,
    pub author_kind: String,
    pub author_label: String,
    pub resolved: bool,
    pub created_at: DateTime<FixedOffset>,
    /// コメント時点で選択された本文の該当箇所全文。
    pub anchor_text: Option<String>,
    /// 行コメントが対応する本文側。`note_version` の場合のみ設定される。
    pub anchor_side: Option<String>,
    /// 対応する本文中の行位置 (1-indexed)。
    pub start_line: Option<i32>,
    pub end_line: Option<i32>,
}

#[cfg_attr(test, derive(serde::Deserialize))]
#[derive(Debug, Serialize, JsonSchema, PartialEq, Eq)]
pub struct ReadCommentsResult {
    pub comments: Vec<CommentDto>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ResolveCommentParams {
    pub comment_id: Uuid,
    pub resolved: bool,
}

#[cfg_attr(test, derive(serde::Deserialize))]
#[derive(Debug, Serialize, JsonSchema, PartialEq, Eq)]
pub struct ResolveCommentResult {
    pub comment: CommentDto,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ReplyCommentParams {
    /// 返信先コメント ID
    pub parent_id: Uuid,
    pub body: String,
}

#[cfg_attr(test, derive(serde::Deserialize))]
#[derive(Debug, Serialize, JsonSchema, PartialEq, Eq)]
pub struct ReplyCommentResult {
    pub comment: CommentDto,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct EvalPythonParams {
    /// 実行する Python コード本体 (utf-8)
    pub code: String,
    /// 実行中に Python の sys.stdin に流す入力
    pub stdin: Option<String>,
    /// wall-clock 上限。MCP 層の上限値を超える指定は invalid_params で拒否する。
    pub timeout_secs: Option<u32>,
    /// stdout + stderr の合計バイト数の上限。MCP 層の上限値を超える指定は
    /// invalid_params で拒否する。
    pub max_output_bytes: Option<u32>,
}

#[cfg_attr(test, derive(serde::Deserialize))]
#[derive(Debug, Serialize, JsonSchema, PartialEq, Eq)]
pub struct EvalPythonResult {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct EvalIndicatorParams {
    /// 評価する indicator の name。戦略 scope に同名があれば優先、無ければ global を採用する。
    pub name: String,
    /// indicator の `input_schema` (JSON Schema) で validation される引数オブジェクト。
    #[schemars(schema_with = "any_json_schema")]
    pub args: serde_json::Value,
    /// wall-clock 上限 (秒)。MCP 層の上限値を超える指定は invalid_params で拒否する。
    pub timeout_secs: Option<u32>,
    /// stdout + stderr の合計バイト数の上限。MCP 層の上限値を超える指定は
    /// invalid_params で拒否する。
    pub max_output_bytes: Option<u32>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ExecuteOperationParams {
    /// 実行する保存済み定義の name。
    pub name: String,
    /// 定義の input_schema に従う JSON 入力。
    #[schemars(schema_with = "any_json_schema")]
    pub args: serde_json::Value,
    /// sealed payload の指定範囲を bounded file として渡す入力。
    #[serde(default)]
    pub payload_inputs: Vec<OperationPayloadInput>,
    /// 指定した場合、出力内の数値を既存 evaluation へ保存する出力名と JSON Pointer。
    #[serde(default)]
    pub numeric_pointers: Option<BTreeMap<String, String>>,
    /// wall-clock 上限 (秒)。MCP 層の上限値を超える指定は拒否する。
    pub timeout_secs: Option<u32>,
    /// stdout + stderr の合計バイト数の上限。
    pub max_output_bytes: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct OperationPayloadInput {
    /// args に file reference を挿入する field。
    pub field: String,
    pub payload_id: Uuid,
    #[serde(default)]
    pub pointer: String,
    #[serde(default)]
    pub cursor: Option<u64>,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Serialize, JsonSchema, PartialEq)]
#[cfg_attr(test, derive(Deserialize))]
pub struct ExecutionPayloadRefDto {
    pub id: Uuid,
    pub task_id: Uuid,
    pub kind: String,
    pub digest: String,
    pub item_count: u64,
    pub byte_count: u64,
    pub source_revision: Option<String>,
    #[schemars(schema_with = "any_json_schema")]
    pub source_locator: Option<serde_json::Value>,
    #[schemars(schema_with = "any_json_schema")]
    pub source_metadata: serde_json::Value,
}

#[derive(Debug, Serialize, JsonSchema, PartialEq)]
#[cfg_attr(test, derive(Deserialize))]
pub struct ExecuteOperationResult {
    pub input_payload: ExecutionPayloadRefDto,
    pub output_payload: Option<ExecutionPayloadRefDto>,
    /// 数値 projection の記録に成功した場合の評価 ID。
    pub evaluation_id: Option<Uuid>,
    /// projection を要求して失敗した場合の理由。未要求時は null。
    pub projection_error: Option<NumericProjectionError>,
    pub exit_code: i32,
    pub stderr: String,
}

#[derive(Debug, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(Deserialize))]
pub enum NumericProjectionError {
    InvalidProjection,
    RecordingFailed,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ReadExecutionPayloadParams {
    pub payload_id: Uuid,
    #[serde(default)]
    pub pointer: String,
    #[serde(default)]
    pub cursor: u64,
    #[serde(default = "default_payload_page_limit")]
    pub limit: usize,
}

fn default_payload_page_limit() -> usize {
    100
}

#[derive(Debug, Serialize, JsonSchema, PartialEq)]
#[cfg_attr(test, derive(Deserialize))]
pub struct ReadExecutionPayloadResult {
    pub payload_id: Uuid,
    pub pointer: String,
    #[schemars(schema_with = "any_json_schema")]
    pub data: serde_json::Value,
    pub cursor: u64,
    pub next_cursor: Option<u64>,
    pub total_count: u64,
    pub digest: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct CaptureDatasetParams {
    /// 登録済み provider の固定キー。
    pub provider: String,
    #[schemars(schema_with = "any_json_schema")]
    pub params: serde_json::Map<String, serde_json::Value>,
    pub page_size: Option<usize>,
}

#[derive(Debug, Serialize, JsonSchema, PartialEq)]
#[cfg_attr(test, derive(Deserialize))]
pub struct CaptureDatasetResult {
    pub payload: ExecutionPayloadRefDto,
}

#[derive(Debug, Serialize, JsonSchema, PartialEq)]
#[cfg_attr(test, derive(Deserialize))]
pub struct ReadTaskExecutionSnapshotResult {
    #[schemars(schema_with = "any_json_schema")]
    pub definition: Option<serde_json::Value>,
    pub digest: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct QueryYoutubeParams {
    /// YouTube 動画の URL
    pub youtube_url: String,
    /// 動画について回答する質問。1 件以上指定する。
    pub questions: Vec<String>,
}

#[cfg_attr(test, derive(serde::Deserialize))]
#[derive(Debug, Serialize, JsonSchema, PartialEq, Eq)]
pub struct QueryYoutubeResult {
    pub text: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ReadPageParams {
    /// 読み取るページの HTTP または HTTPS URL
    pub url: String,
    /// ページ本文について知りたいこと
    pub prompt: String,
}

#[cfg_attr(test, derive(serde::Deserialize))]
#[derive(Debug, Serialize, JsonSchema, PartialEq, Eq)]
pub struct ReadPageResult {
    pub url: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retrieved_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SearchWebParams {
    /// 検索したい内容を表す自然文の問い合わせ
    pub query: String,
    /// 検索対象。省略時は general
    #[serde(default)]
    pub topic: Option<SearchWebTopic>,
    /// 検索対象の記事公開時期
    #[serde(default)]
    pub time_range: Option<SearchWebTimeRange>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SearchWebTopic {
    General,
    News,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SearchWebTimeRange {
    Day,
    Week,
    Month,
    Year,
}

#[cfg_attr(test, derive(serde::Deserialize))]
#[derive(Debug, Serialize, JsonSchema, PartialEq, Eq)]
pub struct SearchWebResult {
    pub results: Vec<SearchWebArticle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retrieved_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[cfg_attr(test, derive(serde::Deserialize))]
#[derive(Debug, Serialize, JsonSchema, PartialEq, Eq)]
pub struct SearchWebArticle {
    pub title: String,
    pub url: String,
    pub published_date: Option<String>,
    pub snippet: String,
}

#[cfg_attr(test, derive(serde::Deserialize))]
#[derive(Debug, Serialize, JsonSchema, PartialEq)]
pub struct EvalIndicatorResult {
    /// 評価された indicator の id。
    pub indicator_id: Uuid,
    /// 解決された scope (`global` / `strategy`)。
    pub scope: String,
    /// 成功した評価の記録 ID。exec Pod が失敗した場合は `null`。
    pub evaluation_id: Option<Uuid>,
    /// stdout 最終行を JSON parse し output_schema で validation 済みの値。
    /// exec Pod が exit_code != 0 で終わった場合は null (stderr / exit_code を見ること)。
    /// stdout 最終行が JSON として parse できない / output_schema に合致しない場合は
    /// MCP エラー (invalid_params) で失敗するため、本フィールドには到達しない。
    #[serde(default)]
    #[schemars(schema_with = "any_json_schema")]
    pub output: Option<serde_json::Value>,
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ReadMacroIndicatorParams {
    /// indicator の id。利用可能な id は search_refs で確認できる
    pub indicator_id: String,
    /// 取得開始日 (YYYY-MM-DD, inclusive)
    pub from: NaiveDate,
    /// 取得終了日 (YYYY-MM-DD, inclusive)
    pub to: NaiveDate,
}

#[cfg_attr(test, derive(serde::Deserialize))]
#[derive(Debug, Serialize, JsonSchema, PartialEq)]
pub struct IndicatorObservationDto {
    pub date: NaiveDate,
    /// FRED から取得した原単位で返す
    pub value: f64,
}

#[cfg_attr(test, derive(serde::Deserialize))]
#[derive(Debug, Serialize, JsonSchema, PartialEq)]
pub struct ReadMacroIndicatorResult {
    pub indicator_id: String,
    /// 日付昇順。データが無ければ空配列
    pub observations: Vec<IndicatorObservationDto>,
}

mod short_selling;
mod valuation;
pub use short_selling::*;
pub use valuation::*;

#[cfg(test)]
mod tests {
    use super::WriteNoteParams;

    #[test]
    fn write_note_kind_deserialization_distinguishes_missing_null_and_value() {
        fn parse(json: &str) -> Option<Option<String>> {
            serde_json::from_str::<WriteNoteParams>(json)
                .expect("valid write_note parameters")
                .kind
        }

        assert_eq!(
            (
                parse("{}"),
                parse(r#"{"kind":null}"#),
                parse(r#"{"kind":"example-kind"}"#),
            ),
            (None, Some(None), Some(Some("example-kind".into()))),
        );
    }
}
