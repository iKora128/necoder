//! acp_client — Claude Code を ACP（Agent Client Protocol）で包む接続層（M4）。
//!
//! ROADMAP M4: `claude-agent-acp` を子プロセスで起動し、ACP で会話する。この層は接続・セッション・
//! プロンプト送信/更新受信までを担い、UI（agent_panel）はチャネル越しに駆動する。
//! まずは **起動 + initialize ハンドシェイク**（＝「繋がる」ことの土台）。session/prompt は継続。
//!
//! 実行時検証: `claude-agent-acp` バイナリ + Claude 認証が要る（実環境で live 検証済み）。

pub mod background;
pub mod codex_limits;
pub mod connections;
pub mod connector;
pub mod custom;
pub mod deploy;
pub mod history;
mod install;
pub mod mcp;
pub mod preset;
pub mod readiness;
pub mod registry;
pub mod setup;
pub mod usage;

use acp::schema::v1;
use acp::schema::ProtocolVersion;
use agent_client_protocol as acp;
use anyhow::{Context as _, Result};
use futures::channel::mpsc;
use futures::{FutureExt, StreamExt};
use host::{CommandSpec, Host, LocalHost};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::{OnceLock, RwLock};
use std::time::Duration;

pub use custom::{
    Agent, AgentCatalog, CustomAgent, CustomAgentSpec, CustomLaunch, DeployOutcome, LaunchError,
    LaunchPlan,
};

/// エージェントが `initialize` の `authMethods` で広告したログイン方式の 1 つ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthChoice {
    /// [`SessionCommand::Authenticate`] で返す id。
    pub id: String,
    /// エージェントが付けた表示名（翻訳しない）。
    pub name: String,
}

/// 権限リクエストの選択肢の種類（UI のスタイル分け用。ACP `PermissionOptionKind` を簡約）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionKind {
    /// 今回だけ許可。
    Allow,
    /// 常に許可（記憶する）。
    AllowAlways,
    /// 今回だけ拒否。
    Reject,
    /// 常に拒否（記憶する）。
    RejectAlways,
    /// 未知（プロトコル拡張）。中立スタイルで出す。
    Other,
}

/// 権限リクエストの 1 選択肢（許可 / 常に許可 / 拒否 など）。UI がボタンにする。
#[derive(Debug, Clone)]
pub struct PermissionChoice {
    pub label: String,
    pub kind: PermissionKind,
}

/// セッション設定オプションの意味カテゴリ（UI がモデル・思考量・その他へ振り分ける）。
/// ACP `SessionConfigOptionCategory` を簡約（ModelConfig と未知のカテゴリは `Other` に畳む）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigCategory {
    /// モデル選択。
    Model,
    /// 思考/推論レベル（effort 相当）。
    ThoughtLevel,
    /// 権限モード。Claude Code と codex-acp は `session/set_mode` の modes と**同じ物を二重に**広告する
    /// ので、UI は出さない（権限モードは modes の側で扱う・O16）。
    Mode,
    /// その他（Fast mode・Codex の Collaboration mode など）。
    Other,
}

/// 設定の値。select は **value_id**、boolean は on / off（`session/set_config_option` の
/// `type: "boolean"`）。保存・比較・送信はこの形だけを使い、表示名は描画にしか使わない。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigValue {
    /// select の value_id（`opus[1m]` / `xhigh`）。
    Id(String),
    /// boolean の on / off。
    Bool(bool),
}

impl ConfigValue {
    /// 設定ファイル（`agent_config_defaults`）に書く形。select は value_id、boolean は `true` / `false`。
    pub fn to_stored(&self) -> String {
        match self {
            ConfigValue::Id(value_id) => value_id.clone(),
            ConfigValue::Bool(on) => on.to_string(),
        }
    }

    fn to_acp(&self) -> v1::SessionConfigOptionValue {
        match self {
            ConfigValue::Id(value_id) => v1::SessionConfigOptionValue::value_id(value_id.clone()),
            ConfigValue::Bool(on) => v1::SessionConfigOptionValue::boolean(*on),
        }
    }
}

/// select の 1 択。`value_id` が保存・比較・送信の鍵で、`name` / `description` は描画専用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigChoice {
    pub value_id: String,
    pub name: String,
    /// エージェントが付けた説明（Claude Code の既定のモデルなら、実際に使うモデルの名前）。
    pub description: Option<String>,
}

/// 設定の種類と今の値。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigKind {
    /// 選択式（モデル・思考量・Collaboration mode 等）。`current` は value_id。
    Select {
        current: String,
        choices: Vec<ConfigChoice>,
    },
    /// on / off（Fast mode 等）。
    Boolean { current: bool },
}

/// エージェントが広告する 1 つの設定（モデル・思考レベル・Fast mode 等）。
/// ACP `SessionConfigOption` を UI 非依存に簡約したもの。UI はこれだけを選択肢として出す（捏造しない）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigOption {
    pub config_id: String,
    /// 設定の表示名（`Fast mode`）。描画専用。
    pub name: String,
    /// 設定の説明。Claude Code の Fast mode は、使えない時にその理由もここへ足してくる。
    pub description: Option<String>,
    pub category: ConfigCategory,
    pub kind: ConfigKind,
}

impl ConfigOption {
    /// 今の値。
    pub fn current(&self) -> ConfigValue {
        match &self.kind {
            ConfigKind::Select { current, .. } => ConfigValue::Id(current.clone()),
            ConfigKind::Boolean { current } => ConfigValue::Bool(*current),
        }
    }

    /// select の選択肢（boolean は空）。
    pub fn choices(&self) -> &[ConfigChoice] {
        match &self.kind {
            ConfigKind::Select { choices, .. } => choices,
            ConfigKind::Boolean { .. } => &[],
        }
    }

    /// `value` をこの設定へ送れるか。select は**広告された value_id と完全一致**する時だけ
    /// （表示名や似た綴りで当てにいかない）、boolean は on / off のどちらでも。
    pub fn offers(&self, value: &ConfigValue) -> bool {
        match (&self.kind, value) {
            (ConfigKind::Select { choices, .. }, ConfigValue::Id(value_id)) => {
                choices.iter().any(|choice| choice.value_id == *value_id)
            }
            (ConfigKind::Boolean { .. }, ConfigValue::Bool(_)) => true,
            _ => false,
        }
    }

    /// 設定ファイルに書いた値（[`ConfigValue::to_stored`]）を、この設定の種類に合わせて読み戻す。
    /// 種類が合わない・広告に無い値は `None`（＝送らずエージェントの今の値のまま）。
    pub fn value_from_stored(&self, stored: &str) -> Option<ConfigValue> {
        let value = match &self.kind {
            ConfigKind::Select { .. } => ConfigValue::Id(stored.to_string()),
            ConfigKind::Boolean { .. } => ConfigValue::Bool(stored.parse().ok()?),
        };
        self.offers(&value).then_some(value)
    }
}

/// 権限リクエストに含まれるファイル編集の差分（accept/reject の diff レビュー用）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PermissionDiff {
    pub path: String,
    /// 変更前の内容（新規ファイルなら `None`）。
    pub old_text: Option<String>,
    pub new_text: String,
}

/// ツール呼び出しの種別（ACP `ToolKind` の UI 非依存な写し）。表示の分岐に使う。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolCallKind {
    Read,
    Edit,
    Delete,
    Move,
    Search,
    Execute,
    Think,
    Fetch,
    Other,
}

/// 1 ツール呼び出しの情報（`ToolCall` = 開始 / `ToolCallUpdate` = 更新 を UI 非依存に簡約）。
/// transcript に「何をした・どのファイル・before/after・出力」を出すための素材。
/// 更新では未変更フィールドは None / 空（＝据え置き）で届く。
#[derive(Debug, Clone)]
pub struct ToolCallInfo {
    /// 相関 ID（開始と更新を結ぶ）。
    pub id: String,
    /// 人間可読タイトル（例「Edit src/main.rs」）。更新では None のことがある。
    pub title: Option<String>,
    pub kind: Option<ToolCallKind>,
    /// 触ったファイル（パス）。
    pub locations: Vec<String>,
    /// ファイル編集の差分（Edit 系。before/after）。
    pub diffs: Vec<PermissionDiff>,
    /// 実行出力など本文テキスト（Bash 出力・要約等）。
    pub output: Option<String>,
    /// 完了したか（Some(true)=成功 / Some(false)=失敗 / None=進行中・不明）。
    pub completed: Option<bool>,
    /// サブエージェントの手順なら、それを走らせている親のツール呼び出しの相関 ID（O17）。
    /// Claude は `_meta.claudeCode.parentToolUseId` に載せる（Task / Agent ツールの id）。
    pub parent: Option<String>,
}

/// プラン 1 項目の状態（ACP `PlanEntryStatus` の写し）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanStatus {
    /// 未着手。
    Pending,
    /// 進行中（UI では ● スレッド色）。
    InProgress,
    /// 完了。
    Completed,
}

/// エージェントの実行プラン 1 項目（ACP `SessionUpdate::Plan` の写し・M12-9）。
/// プランは毎回**全量置換**で届く（差分ではない）。
#[derive(Debug, Clone)]
pub struct PlanItem {
    pub content: String,
    pub status: PlanStatus,
}

/// エージェントが広告する slash コマンド 1 件（ACP `AvailableCommand` の簡約・O2）。
/// composer の `/` 補完が名前・説明・引数ヒントを並べる。呼び出しは `/{name} 引数` の平文 prompt。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashCommand {
    /// コマンド名（先頭の `/` は含まない）。例: `compact` / Claude の MCP prompt は `mcp:server:cmd` /
    /// Codex の skill は `$name`。
    pub name: String,
    pub description: String,
    /// 引数の入力ヒント（`input: Unstructured { hint }`）。引数を取らないコマンドは `None`。
    pub hint: Option<String>,
}

/// エージェントの「目標」（`/goal`）の状態。Claude / Codex が `SessionInfoUpdate._meta.goal` で送る
/// 拡張の `status` を簡約したもの（知らない値は [`GoalStatus::Other`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoalStatus {
    Active,
    Paused,
    Blocked,
    Complete,
    /// 利用上限・予算上限で止まった（Codex の `usageLimited` / `budgetLimited` → `limited`）。
    Limited,
    Other,
}

/// 目標への操作（O17）。Codex は initialize の `_meta.goal` で操作の入口（`controlMethod`）と使える
/// 操作（`actions`）を広告する。目標を立てる（set）のは `/goal <目的>` の prompt で足りるので扱わない。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoalAction {
    Pause,
    Resume,
    Clear,
}

impl GoalAction {
    fn as_str(self) -> &'static str {
        match self {
            GoalAction::Pause => "pause",
            GoalAction::Resume => "resume",
            GoalAction::Clear => "clear",
        }
    }

    fn parse(action: &str) -> Option<Self> {
        match action {
            "pause" => Some(GoalAction::Pause),
            "resume" => Some(GoalAction::Resume),
            "clear" => Some(GoalAction::Clear),
            _ => None,
        }
    }
}

/// initialize の `_meta.goal` から (操作の入口, 使える操作)。入口は拡張メソッド（`_` で始まる）だけ
/// 受ける（広告を根拠に標準のメソッドを呼ばない）。使える操作が無ければ None。
fn goal_controls(meta: Option<&v1::Meta>) -> Option<(String, Vec<GoalAction>)> {
    let goal = meta?.get("goal")?;
    let method = goal
        .get("controlMethod")?
        .as_str()
        .filter(|method| method.starts_with('_'))?
        .to_string();
    let actions: Vec<GoalAction> = goal
        .get("actions")?
        .as_array()?
        .iter()
        .filter_map(|action| action.as_str().and_then(GoalAction::parse))
        .collect();
    (!actions.is_empty()).then_some((method, actions))
}

/// エージェントが追っている目標（`/goal <objective>` で立つ・O2）。composer の上に 1 行で出す。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentGoal {
    pub objective: String,
    pub status: GoalStatus,
}

/// Elicitation（選択肢付き質問）の 1 フィールド。ACP の `ElicitationSchema` の 1 プロパティ
/// （単一選択 = enum/oneOf 付き string / 複数選択 = anyOf 付き array）を UI 非依存に簡約したもの。
#[derive(Debug, Clone)]
pub struct ElicitationField {
    /// スキーマ上のプロパティ名（応答 content のキーになる）。
    pub name: String,
    /// 表示ラベル（プロパティの title、無ければ name）。
    pub label: String,
    /// 選択肢。
    pub options: Vec<ElicitationChoice>,
    /// 複数選択か（true = ACP の array プロパティ。応答は `StringArray` で返す）。
    pub multi: bool,
    /// この質問に付いた自由入力の Other 欄のプロパティ名（O17）。あれば UI は選択肢の下に
    /// 入力欄を出し、書いた文字を**この名前**で返す（選択と両方返してよい。どう読むかは
    /// エージェント側: Claude の AskUserQuestion は、単一選択なら「選ばずに書いた = 答え」
    /// 「選んで書いた = 選択に添えるメモ」、複数選択なら選択に足す）。
    pub custom_answer: Option<String>,
}

/// Elicitation の 1 選択肢（ACP `EnumOption` / `enum` 値の簡約）。
#[derive(Debug, Clone)]
pub struct ElicitationChoice {
    /// 応答で返す値（`const`）。
    pub value: String,
    /// 表示名（`title`、`enum` 値なら値そのもの）。
    pub title: String,
    /// 補足説明（あれば）。
    pub description: Option<String>,
}

/// UI へ流すストリーミングイベント（ACP の `SessionUpdate` を UI 非依存に簡約したもの）。
/// agent_panel はこれを受けて transcript を逐次更新する。
#[derive(Debug, Clone)]
pub enum AgentEvent {
    /// エージェント本文の増分テキスト（`AgentMessageChunk`）。
    AgentChunk(String),
    /// 思考の増分テキスト（`AgentThoughtChunk`）。
    ThoughtChunk(String),
    /// ツール呼び出しの開始（`ToolCall`）。タイトル・種別・触ったファイル・差分・出力を含む。
    ToolStarted(ToolCallInfo),
    /// ツール呼び出しの更新（`ToolCallUpdate`）。実行後の出力・差分・完了状態が後追いで届く。
    /// `id` で開始時のエントリに紐づける。
    ToolUpdated(ToolCallInfo),
    /// コンテキスト使用量の更新（`UsageUpdate`）。`used`/`size` はトークン数。
    Usage { used: u64, size: u64 },
    /// 会話の累計コスト（`UsageUpdate.cost`・O11）。Claude はターンの結果ごとに**会話全体の累計**
    /// （Claude Code の推定）を送る。ターンの分は UI が前回との差で数える（`session/load` で引き継いだ
    /// 会話の最初の値は、トランスクリプトに残る過去の分を含む）。
    SessionCost { amount: f64, currency: String },
    /// レート制限の知らせ（O11）。Claude は `usage_update._meta["_claude/rateLimit"]` で送ってくる。
    /// アカウント単位の値。1 回の知らせに全部の窓が載るとは限らないので、受け手は窓ごとに差し替える。
    RateLimits(usage::RateLimits),
    /// claude.ai のコネクタの接続状態（ターンの始めの `system/init`・
    /// [`preset::SessionPreset::watch_connectors`] を立てたセッションだけ）。
    Connectors(ConnectorReport),
    /// コネクタが 1 つも使えなかったので、このターンを畳んで Claude を起こし直し、同じ指示を
    /// 送り直している（UI はターンを続けたまま、一言だけ出す）。
    ConnectorsReconnecting,
    /// 起こし直してもコネクタに繋がらなかった。このターンはコネクタ無しで進む。
    ConnectorsUnavailable,
    /// ターンに使ったトークン（`PromptResponse._meta.quota`・O11）。`TurnEnded` の直前に流す。
    TurnUsage(usage::TurnTokens),
    /// ターンの外で続いている仕事（裏のコマンド・自分から動き直した走り・予約した起床）が変わった。
    /// 届くたびに**全量置換**。Claude だけが送る（[`background`]）。UI はこれが残っている間、
    /// 「使っていないエージェント」として止めない。
    BackgroundWork(background::BackgroundWork),
    /// エージェントが広告する権限モード一覧 + 現在モード（セッション開始時）。`(mode_id, 表示名)`。
    Modes {
        modes: Vec<(String, String)>,
        current: String,
    },
    /// 現在モードが変わった（`CurrentModeUpdate`）。mode_id。
    ModeChanged(String),
    /// エージェントが広告する設定オプション（モデル・思考レベル等）。セッション開始時 + 変更時。
    /// 空でも「広告あり（＝実反映できる）」の意味で送る。UI は該当セレクタを実選択肢に置き換える。
    Configs(Vec<ConfigOption>),
    /// エージェントがツール実行/ファイル編集の許可を求めてきた（`session/request_permission`）。
    /// `respond` に**選んだ選択肢の添字**を送ると応答する。sender を drop するとキャンセル扱い。
    /// このイベントの間、当該ターンはエージェント側でブロックしている（応答するまで進まない）。
    PermissionRequest {
        title: String,
        /// ツールの種別（読む / 書く / 実行 / Web …）。エージェントが言わなければ `None`。
        kind: Option<ToolCallKind>,
        /// このツール呼び出しが触る場所（`locations` と差分のパス、それに rawInput の
        /// `file_path` / `path`。重複なし）。Chat モードはこれで「チャットのフォルダか・渡された
        /// ファイルか・それ以外か」を裁く（`chat_core::policy`）。**ACP はツール名を運ばない**ので、
        /// 裁定の材料は `kind` とここだけ。
        paths: Vec<String>,
        diffs: Vec<PermissionDiff>,
        /// Diff の無いツール（Bash/Fetch/MCP 等）の実引数（rawInput）を整形 JSON で。承認前に
        /// 「何が実行されるか」を必ず可視化する（tool poisoning 対策・ACP #1979 / GHSA-f2g4）。
        raw_input: Option<String>,
        options: Vec<PermissionChoice>,
        /// 許可を求めている道具の呼び出しの id（先に届いた `ToolStarted` と同じ）。題名の無い要求
        /// （codex-acp の MCP の承認）は、これで先の呼び出しの題名を引く。
        tool_call_id: String,
        /// MCP の道具の呼び出しへの承認か（[`is_mcp_tool_request`]）。codex-acp はこれを種別「実行」で
        /// 送ってくるので、種別だけでは shell と見分けられない。
        mcp_tool: bool,
        respond: mpsc::UnboundedSender<usize>,
    },
    /// エージェントの実行プラン全量（`SessionUpdate::Plan`）。UI は常設チェックリストへ置換反映する。
    Plan(Vec<PlanItem>),
    /// エージェントが使える slash コマンドの一覧（`AvailableCommandsUpdate`）。届くたびに**全量置換**
    /// （差分ではない）。`session/new` / `session/load` の直後＝**待機中**に届くのが普通なので、
    /// [`run_session_on`] は待機中も update を読む。
    Commands(Vec<SlashCommand>),
    /// 会話名が変わった（`SessionInfoUpdate.title`）。`None` = エージェントが名前を消した（null）。
    /// 名前を含まない `SessionInfoUpdate`（`_meta` だけの通知）では流さない。Claude はターン終了の
    /// 数秒後（待機中）に送ってくる。
    TitleChanged(Option<String>),
    /// 目標（`/goal`）が変わった（`SessionInfoUpdate._meta.goal`）。`None` = 目標が消えた。
    GoalChanged(Option<AgentGoal>),
    /// このエージェントが受ける目標への操作（O17）。広告したエージェントだけ、セッションが開いた
    /// 直後（SessionStarted の次）に 1 回。
    GoalControls(Vec<GoalAction>),
    /// エージェントが選択肢付きの質問（Elicitation・form）を出した。**選択式フィールドのみ対応**し、
    /// テキスト/数値/真偽を含むフォームは UI へ出さず即 Decline する（下の handler で弾く）。
    /// `respond` に **(name, 選んだ値の並び) の群**を送ると Accept、`None` を送ると Decline。
    /// 単一選択フィールドは要素 1 つ、複数選択は 0 個以上。自由入力の答えは
    /// `(field.custom_answer, [書いた文字])` として同じ群に入れる（O17）。drop で Cancel。
    ElicitationRequest {
        message: String,
        fields: Vec<ElicitationField>,
        respond: mpsc::UnboundedSender<Option<Vec<(String, Vec<String>)>>>,
    },
    /// prompt を**実際にエージェントへ送った**（ターン開始）。UI はこれで `running` を立てる。
    /// 楽観 UI（送信時に立てる）だけだと、生成中に積んで後回し（deferred）になった prompt が
    /// 走る時に誰も running を立て直せず「生成中なのにアイドル表示」になる。ACP の実送信を正とする。
    TurnStarted,
    /// 1 ターン（prompt→応答）が完了した（`StopReason`）。`reason` で正常完了/中断を区別する。
    TurnEnded { reason: TurnEnd },
    /// エラー（接続断・プロトコル異常・起動失敗など）。
    Failed(String),
    /// エージェントが `auth_required`（`-32000`）を返し、ACP でログインできる方式を広告している
    /// （[`SessionPreferences::login_prompt`] の時だけ流す）。UI は方式を選ばせて
    /// [`SessionCommand::Authenticate`] を送る。`detail` = 前のログインが通らなかった理由。
    /// ログイン待ちの間に届いた prompt は捨て、捨てたことをこのイベントで UI に返す（生成中のまま残さない）。
    AuthRequired {
        choices: Vec<AuthChoice>,
        detail: Option<String>,
    },
    /// ログイン中にエージェントが標準エラーへ出したログインの URL（画面にだけ出す・保存しない）。
    AuthLoginUrl(String),
    /// ログインが通った。セッションは開いている（開いたまま続けられる）。UI は最後の発話を送り直す。
    AuthLoginCompleted,
    /// 失敗ではないが黙って進めたくない知らせ（MCP サーバを渡せなかった等）。transcript に 1 行
    /// 出すだけで、ターン状態（running / auth_required）には触らない。
    Notice(String),
    /// 接続のキーを渡すセッションなので、リポジトリの `.necoder/task.env` から読まなかった変数の名前
    /// （名前の順・issue #38 H3・[`connections::guarded_from_task_env`]）。言葉にするのは UI（transcript に 1 行）。
    TaskEnvSkipped(Vec<String>),
    /// `session/load` が再生した履歴（O15）。[`SessionPreferences::replay_history`] の時だけ、load が
    /// 成功したら [`AgentEvent::SessionStarted`] の直前に 1 回流す。`items` は古い順・最大
    /// [`history::REPLAY_KEEP`] 件で、`omitted` はそれより前に捨てた項目の数。
    HistoryReplayed {
        items: Vec<history::ReplayItem>,
        omitted: usize,
    },
    /// セッションが開いた（`session/new` または `session/load` の直後・Modes/Configs より前）。
    /// `session_id` はエージェント側の会話の鍵。UI はスレッドに控えて、次にこのスレッドの
    /// エージェントを立ち上げ直すとき [`SessionPreferences::resume`] に渡す。
    /// `resumed` = `session/load` で前回の会話を引き継げた（false は新規セッション）。
    SessionStarted {
        session_id: String,
        resumed: bool,
        /// エージェントが `loadSession` を広告している＝このセッションを畳んでも、次に同じ id で
        /// 会話を引き継げる。UI はこれが `true` のスレッドだけ、使っていないエージェントを止めてよい
        /// （広告しないエージェントを止めると会話の文脈が失われる）。
        resumable: bool,
        /// エージェントが実行中のターンへの差し込み（`_session/steering`）を広告している
        /// （[`steering_supported`]）。UI はこれが `true` のスレッドだけ [`SessionCommand::Steer`] を送り、
        /// それ以外は「中断 → 送り直し」にする。
        steerable: bool,
    },
    /// 差し込み（[`SessionCommand::Steer`]）の結果。送った `Steer` 1 つにつき必ず 1 回（セッションが
    /// 終わった時を除く）。実行中のターンの間にも、ターンが閉じた後にも届く（ターンの終わり際に
    /// 送った分は、エージェントの答えがターンの後になる）。
    Steered { id: u64, outcome: SteerOutcome },
    /// エージェントとの transport が閉じた（プロセス終了・SSH 切断）。**この後セッションは終わる**
    /// （[`run_session_on`] が戻り、イベントチャネルも閉じる）。ターン中なら UI はそのターンを
    /// 畳み、以後の送信は新しいセッションを立ち上げる。待機中にも届く（EOF を待機中も見張るため）。
    SessionLost,
    /// エージェントが起動してすぐ（セッションを開く前に）終わった。終わり方と stderr の末尾を画面に
    /// 出すためのもので、**保存もログもしない**（[`AgentExited`]）。[`run_session_on`] はこれを流して
    /// から同じ [`AgentExited`] のエラーで戻る（UI はそのエラーを `Failed` の文にする）。
    ExitedAtStartup(AgentExited),
}

/// エージェントが起動してすぐ（`session/new` を終える前に）終わった。理由はエージェントが stderr に
/// 書いた末尾。[`run_session_on`] はこの型のエラーで戻る。
///
/// **`Display` には stderr を入れない** — エラーの文はログや保存される transcript に載り得るので、秘密が
/// 混ざり得る stderr は画面（[`Self::stderr`] を読む UI）にだけ出す。stderr の行は、エージェントへ渡した
/// env のうち秘密らしい名前の値と、よく知られた鍵の形を伏せ字にしてある（[`mask_secrets`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentExited {
    /// 終了コード（シグナルで終わった等で無ければ `None`）。
    pub code: Option<i32>,
    /// 終わらせたシグナル（unix だけ・分からなければ `None`）。
    pub signal: Option<i32>,
    /// stderr の末尾（古い順・上限つき・伏せ字済み）。
    pub stderr: Vec<String>,
}

impl std::fmt::Display for AgentExited {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.code, self.signal) {
            (Some(code), _) => write!(
                formatter,
                "エージェントが起動してすぐ終了した（終了コード {code}）"
            ),
            (None, Some(signal)) => write!(
                formatter,
                "エージェントが起動してすぐ終了した（シグナル {signal}）"
            ),
            (None, None) => write!(formatter, "エージェントが起動してすぐ終了した"),
        }
    }
}

impl std::error::Error for AgentExited {}

/// 伏せ字（秘密らしい値の代わりに出す）。
const MASK: &str = "••••";

/// env の名前が秘密を持つ物らしいか（名前を `_` で区切った語で見る）。使用量の指紋の語
/// （`agent_panel::usage` の `CREDENTIAL_WORDS`）のうち、値そのものが秘密になる語だけ。接続先や
/// 置き場（URL・HOME）は理由を読むのに要るので伏せない。
fn is_secret_variable(name: &str) -> bool {
    const SECRET_WORDS: &[&str] = &[
        "KEY",
        "APIKEY",
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "CREDENTIAL",
        "CREDENTIALS",
        "AUTH",
        "OAUTH",
        "BEARER",
        "COOKIE",
        "HEADER",
        "HEADERS",
    ];
    name.to_ascii_uppercase()
        .split('_')
        .any(|word| SECRET_WORDS.contains(&word))
}

/// stderr の行から秘密らしい物を伏せる: エージェントへ渡した env のうち秘密らしい名前の値（6 文字以上）と、
/// よく知られた鍵の形（`sk-…`・`ghp_…`・`xoxb-…`・`AKIA…`・`AIza…` 等 16 文字以上）と `Bearer` の後ろの語。
/// 取りこぼしはあり得るので、伏せた後も画面にだけ出す（保存しない）のが前提。
pub fn mask_secrets<'a>(
    lines: Vec<String>,
    env: impl IntoIterator<Item = (&'a String, &'a String)>,
) -> Vec<String> {
    let mut secrets: Vec<&str> = env
        .into_iter()
        .filter(|(name, value)| is_secret_variable(name) && value.chars().count() >= 6)
        .map(|(_, value)| value.as_str())
        .collect();
    // 長い値から伏せる（短い値が長い値の一部だと、長い方を伏せ損ねる）。
    secrets.sort_by_key(|value| std::cmp::Reverse(value.len()));
    lines
        .into_iter()
        .map(|line| {
            let line = secrets
                .iter()
                .fold(line, |line, secret| line.replace(secret, MASK));
            mask_token_shapes(&line)
        })
        .collect()
}

/// よく知られた鍵の形の語と、`Bearer` の次の語を伏せる（区切りは空白・引用符・`=`・`:`・`,`）。
fn mask_token_shapes(line: &str) -> String {
    const PREFIXES: &[&str] = &[
        "sk-",
        "sk_",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "glpat-",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "AKIA",
        "AIza",
    ];
    let is_delimiter =
        |character: char| character.is_whitespace() || "\"'`=:,;()[]{}<>".contains(character);
    let mut masked = String::with_capacity(line.len());
    let mut word = String::new();
    let mut after_bearer = false;
    let flush = |word: &mut String, masked: &mut String, after_bearer: &mut bool| {
        if word.is_empty() {
            return;
        }
        let shaped =
            word.chars().count() >= 16 && PREFIXES.iter().any(|prefix| word.starts_with(prefix));
        if shaped || *after_bearer {
            masked.push_str(MASK);
        } else {
            masked.push_str(word);
        }
        *after_bearer = word.eq_ignore_ascii_case("bearer");
        word.clear();
    };
    for character in line.chars() {
        if is_delimiter(character) {
            flush(&mut word, &mut masked, &mut after_bearer);
            masked.push(character);
        } else {
            word.push(character);
        }
    }
    flush(&mut word, &mut masked, &mut after_bearer);
    masked
}

/// セッションを開く前に失敗した時、子が終わっていればその終わり方と stderr の末尾を返す（まだ動いて
/// いる＝無言ハングや ACP の食い違いなら `None`）。落ちた直後は終わりの回収と stderr の読み切りが
/// 追いついていないことがあるので少しだけ待つ（終わりは最長 1.5 秒・stderr は最長 0.5 秒）。
async fn startup_exit(
    process: &mut host::HostProcess,
    env: &std::collections::HashMap<String, String>,
) -> Option<AgentExited> {
    let mut status = process.try_exit_status();
    for _ in 0..30 {
        if status.is_some() {
            break;
        }
        async_io::Timer::after(Duration::from_millis(50)).await;
        status = process.try_exit_status();
    }
    let status = status?;
    let tail = process.stderr_tail();
    let waiting = tail.clone();
    let closed = blocking::unblock(move || waiting.wait_closed(Duration::from_millis(500))).await;
    if !closed {
        eprintln!("起動してすぐ終わったエージェントの stderr を読み切れなかった（残りは捨てる）");
    }
    Some(AgentExited {
        code: status.code(),
        signal: status.signal(),
        stderr: mask_secrets(tail.lines(), env),
    })
}

/// ターンの終わり方（ACP `StopReason` の簡約）。UI の「完了/中断」の出し分けに使う。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnEnd {
    /// 正常完了 or 上限到達（`EndTurn` / `MaxTokens` / `MaxTurnRequests`）。
    Completed,
    /// 中断（`Refusal` / `Cancelled`）＝ユーザーの注意を要する終わり方。完了音は鳴らさない。
    Interrupted,
}

/// 差し込み（`_session/steering`）の結果。エージェントの応答の `outcome` を簡約したもの。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteerOutcome {
    /// 実行中のターンに入った（`injected`）。返事は同じターンの続きとして流れる。
    Injected,
    /// エージェントが**自分で新しいターン**を始めた（`startedNewTurn`）。文は届いたが、necoder が
    /// 送った `session/prompt` のターンではない＝そのターンの終わりは知らされない。
    /// `idleBehavior: promptRequired` を読まないアダプタ（codex-acp 1.13.1）が、ターンの閉じた直後に
    /// 差し込みを受けた時だけ起きる（ARCHITECTURE §7.6）。
    StartedTurn,
    /// 走っているターンが無かった（`promptRequired`・または待機中に届いた差し込み）。文は**届いていない**
    /// ＝普通の送信として送り直す。
    TurnOver,
    /// 差し込めなかった（広告が無い・エラー応答・知らない outcome）。文は届いていない。理由つき。
    Refused(String),
}

/// prompt に添える画像 1 枚（ACP の image ブロック）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptImage {
    /// `image/png` など。
    pub mime_type: String,
    /// 中身（base64）。
    pub data: String,
}

/// UI → 常駐セッションへの指示（[`run_session`] が単一チャネルで受ける）。
#[derive(Debug, Clone)]
pub enum SessionCommand {
    /// prompt を送る。
    Prompt(String),
    /// [`AgentEvent::AuthRequired`] の方式（id）でログインする（ACP の `authenticate`）。
    Authenticate(String),
    /// 画像つきの prompt（貼り付けたスクリーンショット・ドロップした画像）。エージェントが
    /// `promptCapabilities.image` を広告していなければ画像は落として、その旨を 1 行知らせる。
    PromptWithImages {
        text: String,
        images: Vec<PromptImage>,
    },
    /// 実行中のターンを中断する（`session/cancel` 通知）。エージェントは
    /// `StopReason::Cancelled` でターンを畳むので、UI には `TurnEnded { Interrupted }` が届く。
    /// **ターン中に受け取れる**必要があるため、ターンループが `read_update` と同時に待つ。
    Cancel,
    /// 権限モードを変更する（`session/set_mode`。引数は mode_id）。
    SetMode(String),
    /// 設定オプション（モデル・思考レベル・Fast mode 等）を変更する（`session/set_config_option`）。
    SetConfig {
        config_id: String,
        value: ConfigValue,
    },
    /// 目標を一時停止 / 再開 / 取り消す（エージェントが広告した拡張メソッド・O17）。
    /// ターン中でも待たずに送る（目標が自走させているターンを止めたい時こそ使う）。
    Goal(GoalAction),
    /// 実行中のターンへ文を差し込む（ACP 拡張 `_session/steering`・ARCHITECTURE §7.6）。ターンを
    /// 止めない。結果は同じ `id` の [`AgentEvent::Steered`] で返る。`TurnOver` / `Refused` の時は
    /// 文は届いていないので、送り直すのは UI の役目（この層は勝手に `session/prompt` にしない）。
    /// 待機中に届いた分は送らずに `TurnOver`。
    Steer {
        id: u64,
        text: String,
        images: Vec<PromptImage>,
    },
}

/// ターンループが待つ 4 系統（エージェントからの更新 / 差し込みの応答 / prompt 応答 / UI からの
/// コマンド）。`select!` の戻り値を所有型にして、`session` と `command_rx` の借用をブロック内で閉じる。
enum TurnEvent {
    Update(Result<acp::SessionMessage, acp::Error>),
    Command(Option<SessionCommand>),
    /// `_session/steering` の応答（[`Steering`]）。
    Steered(Result<serde_json::Value, acp::Error>),
    /// `session/prompt` の応答＝ターンの終端。`Ok` は StopReason、`Err` は API/エージェント側の
    /// 失敗（例: ストリーミング切断）。どちらでもセッション自体は生きている。
    PromptFinished(Result<v1::PromptResponse, acp::Error>),
}

/// 待機中（ターンとターンの間）に待つ 4 系統。エージェントは待機中にも更新を送ってくる
/// （`session/new` 直後のコマンド一覧・ターン後に非同期で付く会話名・自走する目標のターン）。
/// 読まずにおくと SDK のチャネルに溜まり、次の prompt の頭でまとめて流れて遅れる。
enum IdleEvent {
    Update(Result<acp::SessionMessage, acp::Error>),
    Command(Option<SessionCommand>),
    /// ターンの終わり際に送った差し込みの応答（ターンの後に届くことがある）。
    Steered(Result<serde_json::Value, acp::Error>),
    /// transport が閉じた（プロセス終了・SSH 切断）。
    Closed,
}

/// 実行中のターンへの差し込みの拡張メソッド（claude-agent-acp・codex-acp の `STEER_METHOD` /
/// `SESSION_STEERING_METHOD`）。広告は [`steering_supported`]。
const STEER_METHOD: &str = "_session/steering";

/// initialize の**最上位**の `_meta.steering.supported` が `true` か（`agentCapabilities` の中ではない）。
/// claude-agent-acp 0.81.2 / codex-acp 1.13.1 がこの形で広告する。無い・`true` 以外は広告なし。
fn steering_supported(meta: Option<&v1::Meta>) -> bool {
    meta.and_then(|meta| meta.get("steering"))
        .and_then(|steering| steering.get("supported"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

/// `_session/steering` の params。`idleBehavior: promptRequired` は「走っているターンが無ければ
/// 自分でターンを始めず、文を返せ」の頼み（claude-agent-acp は従い、codex-acp 1.13.1 は読まない）。
/// これが無いと、ターンの閉じ際に送った差し込みが necoder の知らないターンになる。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SteerParams {
    session_id: String,
    prompt: Vec<v1::ContentBlock>,
    #[serde(rename = "_meta")]
    meta: serde_json::Value,
}

/// `_session/steering` の応答を [`SteerOutcome`] へ。知らない outcome（codex-acp の `failed` など）と
/// エラー応答は「届いていない」として扱う（送り直す側に倒す＝文を失わない）。
fn steer_outcome(response: Result<serde_json::Value, acp::Error>) -> SteerOutcome {
    match response {
        Ok(response) => match response.get("outcome").and_then(serde_json::Value::as_str) {
            Some("injected") => SteerOutcome::Injected,
            Some("startedNewTurn") => SteerOutcome::StartedTurn,
            Some("promptRequired") => SteerOutcome::TurnOver,
            Some(other) => SteerOutcome::Refused(format!("outcome: {other}")),
            None => SteerOutcome::Refused("outcome がありません".to_string()),
        },
        Err(error) => SteerOutcome::Refused(error.to_string()),
    }
}

/// 応答を待っている差し込み。1 セッション 1 本ずつ送り（codex-acp もセッションごとに 1 本ずつ捌く）、
/// 待っている間に来た分は `waiting` に並べる。応答の future はターンでも待機中でも同じ物を見張る
/// （ターンの閉じ際に送った分の応答はターンの後に届く）。
struct Steering {
    /// 応答を待っている差し込みの id（`response` が生きている間だけ `Some`）。
    in_flight: Option<u64>,
    response: futures::future::Fuse<
        futures::future::BoxFuture<'static, Result<serde_json::Value, acp::Error>>,
    >,
    waiting: std::collections::VecDeque<(u64, String, Vec<PromptImage>)>,
}

impl Steering {
    fn new() -> Self {
        Self {
            in_flight: None,
            response: futures::future::Fuse::terminated(),
            waiting: std::collections::VecDeque::new(),
        }
    }

    /// 応答を受けた: 結果を UI へ流す。待っていた次の分は呼び手が [`Self::waiting`] から取る
    /// （ターン中なら送り、待機中なら [`Self::release_waiting`]）。
    fn settle(
        &mut self,
        response: Result<serde_json::Value, acp::Error>,
        event_tx: &mpsc::UnboundedSender<AgentEvent>,
    ) {
        if let Some(id) = self.in_flight.take() {
            let outcome = steer_outcome(response);
            if let SteerOutcome::Refused(reason) = &outcome {
                eprintln!("差し込みが受け取られなかった: {reason}");
            }
            event_tx
                .unbounded_send(AgentEvent::Steered { id, outcome })
                .ok();
        }
    }

    /// ターンが閉じた: 待っていた（まだ送っていない）分は送らずに「ターンが無かった」で返す。
    /// 応答を待っている分はそのまま（待機中に届く）。
    fn release_waiting(&mut self, event_tx: &mpsc::UnboundedSender<AgentEvent>) {
        for (id, _, _) in self.waiting.drain(..) {
            event_tx
                .unbounded_send(AgentEvent::Steered {
                    id,
                    outcome: SteerOutcome::TurnOver,
                })
                .ok();
        }
    }
}

/// claude.ai のコネクタ（`claude.ai Gmail` など）の接続状態。名前は Claude Code での名前のまま。
///
/// Claude Code は起動直後にコネクタの一覧を取りに行き、取り損ねる（通信の失敗）とそのプロセスの間は
/// 取り直さない。一覧に 1 つも無い・全部が失敗、は「このプロセスでは使えない」を意味する。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConnectorReport {
    pub connected: Vec<String>,
    /// まだ繋いでいる途中（`ToolSearch` は繋がるのを待つので、使えないわけではない）。
    pub pending: Vec<String>,
    /// 繋がらなかった（`failed`）。
    pub failed: Vec<String>,
    /// ログインし直しが要る（`needs-auth`）。起こし直しても直らない。
    pub needs_auth: Vec<String>,
}

impl ConnectorReport {
    /// このプロセスでは 1 つも使えない（一覧に無い・全部失敗）。繋いでいる途中・要ログインは含めない。
    pub fn none_usable(&self) -> bool {
        self.connected.is_empty() && self.pending.is_empty() && self.needs_auth.is_empty()
    }

    /// 一覧に 1 つでも載っている（このアカウントにはコネクタがある）。
    fn any_listed(&self) -> bool {
        !(self.connected.is_empty()
            && self.pending.is_empty()
            && self.failed.is_empty()
            && self.needs_auth.is_empty())
    }
}

/// コネクタが使えなかった時に起こし直す回数（1 つの指示につき）。
const CONNECTOR_RESTARTS: usize = 2;

/// 起こしてから最初の指示を送るまでに置く間（コネクタを見張るセッションだけ）。
///
/// Claude Code はコネクタの一覧を起動の後で取りに行くので、起こしてすぐ送ると、その指示の間は
/// 1 つも見えない（実測 2026-11-09: 0.7 秒で 0 件、1.5 秒で一部、3 秒で揃う）。起こし直しの
/// 2 回目は長めに待つ — 放置明けの最初の通信が数秒 ECONNREFUSED で弾かれる環境があり
/// （本人の Mac で約 8 秒）、その間に取りに行くとまた取り損ねる。
fn connector_grace(restarts: usize) -> std::time::Duration {
    #[cfg(test)]
    if CONNECTORS_EXPECTED_FOR_TEST.get().is_some() {
        return std::time::Duration::ZERO;
    }
    std::time::Duration::from_secs(if restarts >= 2 { 8 } else { 3 })
}

#[cfg(test)]
thread_local! {
    /// テスト用: 印のファイルの代わり（本人のデータフォルダに触れない）。立てている間は待ちも 0。
    static CONNECTORS_EXPECTED_FOR_TEST: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

/// 「このアカウントにはコネクタがある」の印。一覧が空の時に、取り損ねたのか本当に無いのかを
/// 見分ける（無い人のセッションを毎回起こし直さない）。起こし直しても空なら消す。
fn connectors_seen_marker() -> Option<std::path::PathBuf> {
    paths::data_dir().map(|dir| dir.join("claude-connectors-seen"))
}

fn connectors_expected() -> bool {
    #[cfg(test)]
    if let Some(expected) = CONNECTORS_EXPECTED_FOR_TEST.get() {
        return expected;
    }
    connectors_seen_marker().is_some_and(|marker| marker.exists())
}

fn remember_connectors(seen: bool) {
    #[cfg(test)]
    if CONNECTORS_EXPECTED_FOR_TEST.get().is_some() {
        CONNECTORS_EXPECTED_FOR_TEST.set(Some(seen));
        return;
    }
    let Some(marker) = connectors_seen_marker() else {
        return;
    };
    let result = if seen {
        if marker.exists() {
            return;
        }
        marker
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&marker, b""))
    } else {
        match std::fs::remove_file(&marker) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    };
    if let Err(error) = result {
        eprintln!(
            "コネクタの印を更新できない（{}）: {error}",
            marker.display()
        );
    }
}

/// ターンの始めの一覧を見て、起こし直すか決める。
#[derive(Debug, PartialEq, Eq)]
enum ConnectorVerdict {
    Fine,
    Restart,
    GiveUp,
}

fn judge_connectors(report: &ConnectorReport, expected: bool, restarts: usize) -> ConnectorVerdict {
    if !report.none_usable() || !expected {
        ConnectorVerdict::Fine
    } else if restarts < CONNECTOR_RESTARTS {
        ConnectorVerdict::Restart
    } else {
        ConnectorVerdict::GiveUp
    }
}

/// claude-agent-acp が SDK のメッセージをそのまま中継する通知（`emitRawSDKMessages`）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, acp::JsonRpcNotification)]
#[notification(method = "_claude/sdkMessage")]
struct ClaudeSdkMessage {
    #[serde(rename = "sessionId")]
    session_id: String,
    message: serde_json::Value,
}

/// SDK の `system/init` から claude.ai のコネクタの状態を取り出す。init でなければ `None`。
fn connector_report(message: &serde_json::Value) -> Option<ConnectorReport> {
    let field = |key: &str| message.get(key).and_then(serde_json::Value::as_str);
    if field("type") != Some("system") || field("subtype") != Some("init") {
        return None;
    }
    let mut report = ConnectorReport::default();
    let servers = message
        .get("mcp_servers")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten();
    for server in servers {
        let Some(name) = server.get("name").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if !name.starts_with("claude.ai ") {
            continue;
        }
        let bucket = match server.get("status").and_then(serde_json::Value::as_str) {
            Some("connected") => &mut report.connected,
            Some("pending") => &mut report.pending,
            Some("needs-auth") => &mut report.needs_auth,
            // 本人がオフにしたコネクタは数えない。
            Some("disabled") => continue,
            _ => &mut report.failed,
        };
        bucket.push(name.to_string());
    }
    Some(report)
}

/// ACP エージェント（claude-agent-acp）の起動設定。
pub struct AgentCommand {
    managed_npm: Option<(String, String)>,
    /// necoder の置き場の版から起こす時の「使用中」の印。このコマンドが生きている間（＝起こした
    /// プロセスが動いている間）、古い版の掃除はその版を消さない（[`install::VersionLease`]）。
    lease: Option<install::VersionLease>,
    pub path: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    /// 起動時に足す環境変数（レジストリの `env` と設定の上書き分）。空が通常。
    pub env: BTreeMap<String, String>,
}

impl AgentCommand {
    /// 既定エージェント（Claude）の起動コマンド。`cwd` はプロジェクトルート。互換用。
    pub fn claude(cwd: impl Into<PathBuf>) -> Option<AgentCommand> {
        AGENTS.first()?.command(cwd)
    }

    /// claude-agent-acp を起こすコマンドか（necoder の置き場・npx・設定の上書きのどれでも）。
    fn is_claude_adapter(&self) -> bool {
        let mentions = |text: &str| text.contains("claude-agent-acp");
        self.managed_npm
            .as_ref()
            .is_some_and(|(package, binary)| mentions(package) || mentions(binary))
            || mentions(&self.path.to_string_lossy())
            || self.args.iter().any(|arg| mentions(arg))
    }

    /// codex-acp を起こすコマンドか（necoder の置き場・npx・設定の上書きのどれでも）。
    fn is_codex_adapter(&self) -> bool {
        let mentions = |text: &str| text.contains("codex-acp");
        self.managed_npm
            .as_ref()
            .is_some_and(|(package, binary)| mentions(package) || mentions(binary))
            || mentions(&self.path.to_string_lossy())
            || self.args.iter().any(|arg| mentions(arg))
    }

    /// env 無しで組む（既存経路の短縮形・他の crate の試験が偽エージェントを起こす口）。
    pub fn new(path: PathBuf, args: Vec<String>, cwd: PathBuf) -> Self {
        Self {
            managed_npm: None,
            lease: None,
            path,
            args,
            cwd,
            env: BTreeMap::new(),
        }
    }
}

/// 設定（`settings.json` の `agent_servers.<id>`）から来る起動方法の上書き。
///
/// `settings_core` の型をそのまま持ち込まず、この crate の言葉へ写して受け取る
/// （acp_client は設定スキーマを知らないままにする＝依存方向を増やさない）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentOverride {
    /// 起動コマンドを丸ごと差し替える。`None` = 版の解決は通常どおり行い、env だけ足す。
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

/// 選べる ACP エージェント（Zed の external_agents レジストリ準拠）。
/// `bin` は Zed の npx キャッシュ `.bin/` 名、`package` は npx で落とすパッケージ、`extra_args` は
/// ACP モードに入るための追加引数（`-acp` パッケージは不要、gemini/copilot/qwen は `--acp` 等）。
pub struct AgentKind {
    pub id: &'static str,
    pub label: &'static str,
    /// vendor CLI 本体。ACP adapter の `bin` とは別（Claude/Codex は特に別 package）。
    cli_bin: &'static str,
    bin: &'static str,
    /// 公開レジストリ側の id（necoder の `id` とは綴りが違う。例 `copilot` →
    /// `github-copilot-cli`）。`None` = レジストリに項目が無く、`package` だけが頼り。
    registry_id: Option<&'static str>,
    /// npx フォールバック用の npm パッケージ。**レジストリが引けないときの既定値**
    /// （necoder が検証した版。npm 外＝kimi は None）。
    package: Option<&'static str>,
    extra_args: &'static [&'static str],
    /// セットアップ画面の「入れ方」で流す導入コマンド（CLI 本体と必要な ACP アダプタ）。
    pub install_cmd: &'static str,
    /// セットアップ画面の「ログイン」でターミナルに流す認証コマンド（vendor 自身のログイン導線）。
    /// necoder は鍵を持たず、CLI 側の認証にそのまま乗る（Zed の ACP と同じ流儀）。
    pub login_cmd: &'static str,
    /// ブランドアイコンの svg パス（設定画面・スレッドタブで共用）。在庫が無いものは `None`＝モノグラム表示。
    /// カタログ＝アイコンの単一の出所（settings/agent_panel が共に acp_client を依存に持つため）。
    pub icon: Option<&'static str>,
    /// ブランド色（アイコン tint・モノグラム背景）。0xRRGGBB。
    pub brand_color: u32,
    /// アイコンが無い時に出す短いモノグラム（例 codex=">_"）。
    pub monogram: &'static str,
}

/// ログインの跡（資格情報の中身は読まない・在るかだけを見る）。[`AgentKind::configured_auth_state`]
/// （このマシン）と、設定の AI エージェントのページが SSH 先を見る時（[`readiness`]）が同じ表を使う。
pub(crate) struct LoginTraces {
    /// 値があればそのまま使える（API キー）。
    pub(crate) ready_env: &'static [&'static str],
    /// 値があればログインの跡（確かめていない）。
    pub(crate) env: &'static [&'static str],
    /// ホームから見て在ればログインの跡（確かめていない）。
    pub(crate) files: &'static [&'static str],
}

/// OpenCode の資格情報（ホームから見た道）。このマシンでは `XDG_DATA_HOME` も見る（[`opencode_auth_exists`]）。
const OPENCODE_AUTH: &str = ".local/share/opencode/auth.json";

/// エージェントのローカル導入状況（設定画面のステータス表示）。認証状態は見ない（CLI 任せ）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    /// bin がローカルにある（PATH / Zed の npx キャッシュ）。すぐ使える。
    Installed,
    /// bin は無いが npm パッケージがあり npx で初回取得できる。
    Npx,
    /// bin も無く npm 外＝手動導入が要る（例: Kimi=uv/pip）。
    Missing,
}

/// 対応エージェント一覧。先頭（Claude）が既定。Claude 以外は初回 npx/導入 + 各サービス認証が要る。
/// `package` は npx フォールバック用（npm 外＝Kimi は None＝PATH の bin を使う）。`install_cmd`/
/// `login_cmd` はセットアップ画面がターミナルに流す人間向けコマンド（vendor 自身の導線に委譲）。
pub const AGENTS: &[AgentKind] = &[
    AgentKind {
        id: "claude",
        label: "Claude Code",
        cli_bin: "claude",
        bin: "claude-agent-acp",
        registry_id: Some("claude-acp"),
        package: Some("@agentclientprotocol/claude-agent-acp@0.73.0"),
        extra_args: &[],
        install_cmd: "npm i -g @anthropic-ai/claude-code @agentclientprotocol/claude-agent-acp",
        login_cmd: "claude auth login",
        icon: Some("icons/brand-claude.svg"),
        brand_color: 0xd9_77_57,
        monogram: "C",
    },
    AgentKind {
        id: "codex",
        label: "Codex",
        cli_bin: "codex",
        bin: "codex-acp",
        registry_id: Some("codex-acp"),
        package: Some("@agentclientprotocol/codex-acp@1.8.0"),
        extra_args: &[],
        install_cmd: "npm i -g @openai/codex @agentclientprotocol/codex-acp",
        login_cmd: "codex login",
        icon: None,
        brand_color: 0x10_a3_7f,
        monogram: ">_",
    },
    // Gemini CLI（個人アカウントは 2026-06-18 に停止）と Antigravity は組み込みに置かない。Antigravity の
    // ACP の入口は 2 つあり、どちらも足した物として動く: 公開レジストリの `antigravity-acp`（Google 配布の
    // `agy_acp_server`・「エージェントを追加」から。実機の応答は 2026-11-04 に 1.4.5 で確認）と、
    // Antigravity CLI の `agy acp`（公式の案内・settings.json の `agent_servers` に書く・実機は未確認）。
    AgentKind {
        id: "copilot",
        label: "GitHub Copilot",
        cli_bin: "copilot",
        bin: "copilot",
        registry_id: Some("github-copilot-cli"),
        package: Some("@github/copilot@1.0.82"),
        extra_args: &["--acp"],
        install_cmd: "npm i -g @github/copilot",
        login_cmd: "copilot login",
        icon: Some("icons/brand-copilot.svg"),
        brand_color: 0xd0_d5_db,
        monogram: "Co",
    },
    AgentKind {
        id: "qwen",
        label: "Qwen Code",
        cli_bin: "qwen",
        bin: "qwen",
        registry_id: Some("qwen-code"),
        package: Some("@qwen-code/qwen-code@0.22.3"),
        extra_args: &["--acp", "--experimental-skills"],
        install_cmd: "npm i -g @qwen-code/qwen-code",
        login_cmd: "qwen",
        icon: Some("icons/brand-qwen.svg"),
        brand_color: 0x69_50_ef,
        monogram: "Q",
    },
    // OpenCode（sst）: ACP は `opencode acp` サブコマンド。npm `opencode-ai`。
    AgentKind {
        id: "opencode",
        label: "OpenCode",
        cli_bin: "opencode",
        bin: "opencode",
        registry_id: Some("opencode"),
        package: Some("opencode-ai"),
        extra_args: &["acp"],
        install_cmd: "npm i -g opencode-ai",
        login_cmd: "opencode auth login",
        icon: Some("icons/brand-opencode.svg"),
        brand_color: 0xd0_d5_db,
        monogram: "OC",
    },
    // Kimi Code CLI（Moonshot）: ACP は `kimi acp`。PyPI `kimi-cli`（npm 外＝package None）。
    AgentKind {
        id: "kimi",
        label: "Kimi CLI",
        cli_bin: "kimi",
        bin: "kimi",
        registry_id: Some("kimi"),
        package: None,
        extra_args: &["acp"],
        install_cmd: "uv tool install kimi-cli",
        login_cmd: "kimi login",
        icon: Some("icons/brand-kimi.svg"),
        brand_color: 0xd0_d5_db,
        monogram: "K",
    },
    // Grok Build（xAI・Rust TUI）: curl 導入・初回はブラウザ認証。ACP は `grok acp`
    // （opencode/kimi と同じ Rust 系の慣例。README 未記載のため要実機確認）。
    AgentKind {
        id: "grok",
        label: "Grok Build",
        cli_bin: "grok",
        bin: "grok",
        registry_id: Some("grok-build"),
        package: None,
        extra_args: &["acp"],
        install_cmd: "curl -fsSL https://x.ai/cli/install.sh | bash",
        login_cmd: "grok login",
        icon: None,
        brand_color: 0x4b_55_63,
        monogram: "G",
    },
];

/// necoder の置き場（`external_agents/npm`）から、今の解決が使わない ACP アダプタの版を消す
/// （**blocking**・起動時に背景で呼ぶ）。使うのはレジストリのキャッシュにある npm の版と、組み込みの
/// 既定の版。動いているセッションの版は消さない（[`install::VersionLease`]）。レジストリのキャッシュが
/// 読めない時は何もしない（どの版が今の物か分からないので）。
pub fn sweep_stale_adapters() {
    let Some(registry) = registry::load_cached() else {
        return;
    };
    let keep: Vec<String> = registry
        .agents
        .iter()
        // binary も載せている項目の npm の版も残す（組み込みはそれで起きる・`RegistryAgent::npm`）。
        .filter_map(|entry| entry.npm().map(|npx| npx.package.clone()))
        .chain(
            AGENTS
                .iter()
                .filter_map(|agent| agent.package.map(str::to_string)),
        )
        .collect();
    install::sweep_stale_versions(&keep);
}

/// UI のエージェントセレクタに出すラベル一覧（[`AGENTS`] と 1:1 対応・Zed の registry 表示名準拠）。
pub const AGENT_LABELS: &[&str] = &[
    "Claude Code",
    "Codex",
    "GitHub Copilot",
    "Qwen Code",
    "OpenCode",
    "Kimi CLI",
    "Grok Build",
];

/// 設定画面が表示する Agent の利用状態。資格情報そのものは読み出さず、CLI の status、
/// 設定ファイルの存在、またはプロンプト無しの ACP session probe だけで判定する。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentAuthState {
    /// 認証済み status、または ACP initialize → session/new に成功。選択可能。
    Available,
    /// 資格情報・provider 設定は見つかったが、オンラインでの有効性は未確認。
    Configured,
    /// CLI は未導入、または確認できる認証情報が無い。
    SignedOut,
}

static AGENT_AUTH_STATES: OnceLock<RwLock<Vec<AgentAuthState>>> = OnceLock::new();

/// 利用可能、または資格情報の存在まで確認できた Agent。composer はこの一覧を選択肢へ出す。
/// `Configured` は Settings の背景 refresh で session 成功後に `Available` へ昇格する。
pub fn authenticated_agent_labels() -> Vec<&'static str> {
    let states = cached_agent_auth_states();
    AGENTS
        .iter()
        .zip(states)
        .filter_map(|(agent, state)| (state != AgentAuthState::SignedOut).then_some(agent.label))
        .collect()
}

/// [`AgentEvent::Failed`] のメッセージが **認証切れ**（再ログインで直る失敗）かを判定する。
///
/// ACP には専用コード（`-32000 auth_required`）があるが、実際には `-32603 Internal error` の message に
/// 自由文で載せる Agent も多い（例: claude-agent-acp「Internal error: Failed to authenticate: OAuth
/// session expired and could not be refreshed: {"errorKind":"authentication_failed"}」）。ここへ届くのは
/// 文字列だけなので、`-32000` の定型文「Authentication required」も語彙に含める。
/// 語彙は Agent ごとに違うので、Claude / Codex / Copilot / Gemini 系 CLI の実文言に現れる
/// 定型句を大文字小文字無視で拾う。UI はこれが真なら「エラー: …」の一般表示ではなく
/// 「再ログインが必要」のカード（案内 + 再接続導線）を出し、古いトークンを抱えた
/// プロセスを捨てる。誤検知は「再ログイン案内が余計に出る」だけで、取りこぼしより軽い。
pub fn is_auth_failure(message: &str) -> bool {
    const MARKERS: &[&str] = &[
        "authentication_failed",
        "authentication failed",
        "authentication required",
        "failed to authenticate",
        "oauth",
        "not logged in",
        "not authenticated",
        "unauthenticated",
        "unauthorized",
        "invalid api key",
        "invalid_api_key",
        "invalid authentication",
        "auth_required",
        "login required",
        "please run /login",
        "please log in",
        "please login",
    ];
    let lowered = message.to_lowercase();
    MARKERS.iter().any(|marker| lowered.contains(marker))
}

/// [`AgentEvent::Failed`] のメッセージが **セッション終了**（同じプロセスへ何を送っても直らない失敗）かを
/// 判定する。claude-agent-acp は SDK の query ストリームが死ぬと以後の `session/prompt` を
/// 「The Claude Agent session has ended. Please start a new session.」で拒み続ける（認証切れ後の
/// resume が失敗した時もここへ落ちる）。UI はこれが真なら送信路を捨て、次の送信で新プロセスを立てる。
pub fn is_session_ended(message: &str) -> bool {
    const MARKERS: &[&str] = &[
        "session has ended",
        "start a new session",
        "session not found",
        "process exited unexpectedly",
    ];
    let lowered = message.to_lowercase();
    MARKERS.iter().any(|marker| lowered.contains(marker))
}

/// 最後に確認した全 Agent の状態。初回はローカルの軽い CLI/config 判定だけを行う。
pub fn cached_agent_auth_states() -> Vec<AgentAuthState> {
    AGENT_AUTH_STATES
        .get_or_init(|| RwLock::new(detect_configured_agent_states()))
        .read()
        .map(|states| states.clone())
        .unwrap_or_else(|_| vec![AgentAuthState::SignedOut; AGENTS.len()])
}

/// CLI/config 判定に加え、必要な Agent はプロンプト無しの ACP session を短時間だけ開く。
/// probe は並列・タイムアウト付きで、終了時に子プロセスを必ず kill/wait する。
///
/// `disabled`（設定の `enabled_agents` に無い物・`AgentKind::id`）のエージェントは ACP の試しの
/// セッションを起こさない（使わないものを確かめに行かない・O16）。CLI の status（`claude auth status`
/// 等）だけは流す — エージェントは既定でオフなので、これを止めると、入れてログインも済んだ物まで
/// 初回の案内で「準備すると使える」に落ちる。
pub async fn refresh_agent_auth_states(
    cwd: impl Into<PathBuf>,
    disabled: &[String],
) -> Vec<AgentAuthState> {
    let cwd = cwd.into();
    let initial = detect_configured_agent_states();
    let probes = AGENTS
        .iter()
        .zip(initial.iter().copied())
        .map(|(agent, state)| {
            let cwd = cwd.clone();
            let skip = disabled.iter().any(|id| id == agent.id);
            async move {
                if !agent.cli_installed() {
                    return state;
                }
                // status コマンドは最大 2 秒掛かり得るので、この明示 refresh の背景処理にだけ置く。
                // cached_agent_auth_states()/composer render からは絶対に呼ばない（起動遅延の根治）。
                let status_available = match agent.id {
                    "claude" => command_succeeds("claude", &["auth", "status"]),
                    "codex" => command_succeeds("codex", &["login", "status"]),
                    "copilot" => command_succeeds("gh", &["auth", "status"]),
                    _ => false,
                };
                if status_available || state == AgentAuthState::Available {
                    return AgentAuthState::Available;
                }
                if skip {
                    return state;
                }
                if agent.probe_acp_session(cwd).await {
                    AgentAuthState::Available
                } else {
                    state
                }
            }
        });
    let states = futures::future::join_all(probes).await;
    let shared = AGENT_AUTH_STATES.get_or_init(|| RwLock::new(Vec::new()));
    if let Ok(mut current) = shared.write() {
        *current = states.clone();
    }
    states
}

fn detect_configured_agent_states() -> Vec<AgentAuthState> {
    AGENTS
        .iter()
        .map(AgentKind::configured_auth_state)
        .collect()
}

impl AgentKind {
    /// ラベル（例 "Claude"）から引く。
    pub fn by_label(label: &str) -> Option<&'static AgentKind> {
        AGENTS.iter().find(|agent| agent.label == label)
    }

    /// ブランド表示 `(svg パス, モノグラム, ブランド色 0xRRGGBB)`。設定画面・タブで共用。
    pub fn brand(&self) -> (Option<&'static str>, &'static str, u32) {
        (self.icon, self.monogram, self.brand_color)
    }

    /// utility（スレッドタイトル等の一発生成）に使う、既定 Agent ごとの **shell テンプレート**。
    /// プレースホルダ: `{prompt}`=指示・`{excerpt}`=会話冒頭ファイル・`{out}`=最終メッセージ出力先。
    /// stdout にクリーンなタイトルが載るよう各 CLI 差を吸収する（claude -p は素で stdout・codex exec は
    /// agent 実行で stdout が汚いため `--output-last-message`+`cat` で拾う）。`--model` は付けない
    /// ＝各 CLI の既定モデル（＝ユーザーが使い込む既定）をそのまま使う。
    /// **claude/codex は実機検証済み**。未対応（None）は utility スキップ＝
    /// タイトルは既定名のまま（壊れない・Claude 決め打ちもしない）。
    pub fn oneshot(&self) -> Option<&'static str> {
        match self.id {
            // 公式の置き場を PATH より先に見る。npm で入れた古い `claude` が PATH の先にあると、
            // 退役したモデルを呼んで「API Error: 404」を終了コード 0 で出し、それが要約や題に
            // なっていた（2026-11-09・nvm の下の 1.0.120）。
            "claude" => Some(
                r#"cli=claude; for candidate in "$HOME/.local/bin/claude" "$HOME/.claude/local/claude"; do if [ -x "$candidate" ]; then cli="$candidate"; break; fi; done; "$cli" -p "{prompt}" < {excerpt}"#,
            ),
            "codex" => Some(
                r#"codex exec --sandbox read-only --color never --output-last-message {out} "{prompt}" < {excerpt} >/dev/null 2>&1 && cat {out}"#,
            ),
            _ => None,
        }
    }

    /// 認証が切れた時にユーザーへ案内する **再ログインコマンド**（ターミナルで打つ 1 行）。
    /// 対話ログインは ACP 越しに代行できない（ブラウザ・コードのやり取りが要る）ため、
    /// necoder は「何を打てばよいか」を示すに留める。**実機で `--help` を確認したものだけ**載せ、
    /// 未確認の Agent は `None`＝「エージェントの CLI で再ログイン」の汎用文で案内する。
    pub fn login_command(&self) -> Option<&'static str> {
        match self.id {
            "claude" => Some("claude auth login"),
            "codex" => Some("codex login"),
            "opencode" => Some("opencode auth login"),
            _ => None,
        }
    }

    /// **設定 → レジストリ → 組み込みカタログ**の順で起動コマンドを決める（本命の入口）。
    ///
    /// - `settings`: `settings.json` の `agent_servers.<id>`。`command` があれば**そこで確定**
    ///   （版の解決もレジストリ参照もしない＝ユーザーが完全に主導権を持つ逃げ道）。
    /// - `registry`: 公開レジストリのキャッシュ。あれば npm パッケージ版はここが正になる。
    ///   necoder のリリースを待たずに版が進むのはこの経路のおかげ。
    /// - どちらも無ければ [`Self::command`]（組み込みカタログ＝necoder が検証した既定値）。
    ///
    /// `env` は**どの経路でも設定の分を最後に足す**（コマンドは差し替えないが環境だけ変えたい、
    /// を `type: "registry"` で表せるようにするため）。
    pub fn resolve_command(
        &self,
        cwd: impl Into<PathBuf>,
        settings: Option<&AgentOverride>,
        registry: Option<&registry::Registry>,
    ) -> Option<AgentCommand> {
        let cwd = cwd.into();
        let settings_env = settings.map(|s| s.env.clone()).unwrap_or_default();

        // 1) 設定でコマンドごと差し替え。PATH 上の名前も絶対パスも受ける。
        if let Some(override_settings) = settings {
            if let Some(command) = &override_settings.command {
                let path = find_in_path(command).unwrap_or_else(|| PathBuf::from(command));
                let mut args = override_settings.args.clone();
                args.extend(self.extra_args.iter().map(|arg| (*arg).to_string()));
                let mut resolved = AgentCommand::new(path, args, cwd);
                resolved.env = settings_env;
                return Some(resolved);
            }
        }

        // 2) レジストリ。組み込みは npm の版だけをここから取る（binary / uvx の配備は設定で足した
        //    エージェントだけ・組み込みの既定の起動＝PATH / npx は変えない）。npm の配布が無ければ次へ。
        //    binary も載せている項目でも npm の版を取る — `launch()` は binary を先に選ぶので、それで
        //    判断すると claude-acp（両方を載せている）が組み込みの既定の版に戻ったままになる。
        if let Some(entry) = self
            .registry_id
            .and_then(|id| registry.and_then(|reg| reg.agent(id)))
        {
            if let Some(npx) = entry.npm() {
                if npx.args.is_empty() {
                    if let Some(mut resolved) = install::cached_command(
                        &npx.package,
                        self.bin,
                        self.extra_args.iter().map(|arg| arg.to_string()).collect(),
                        cwd.clone(),
                    ) {
                        resolved.env = npx.env.clone();
                        resolved.env.extend(settings_env);
                        return Some(resolved);
                    }
                }
                // 同じ版が npx のキャッシュに在れば直接起こす（`npm exec` の親プロセスを持たない）。
                // レジストリの起動引数が付いている時は npx の解釈に任せる（取り違えない）。
                let cached = npm_npx_cache_root()
                    .filter(|_| npx.args.is_empty())
                    .and_then(|cache| npx_cached_agent(&cache, &npx.package, self.bin));
                if let Some(bin) = cached {
                    let args = self
                        .extra_args
                        .iter()
                        .map(|arg| (*arg).to_string())
                        .collect();
                    let mut resolved = AgentCommand::new(bin, args, cwd);
                    resolved.env = npx.env.clone();
                    resolved.env.extend(settings_env);
                    return Some(resolved);
                }
                if let Some(npx_path) = find_in_path("npx") {
                    let mut args = vec!["-y".to_string(), bounded_npm_spec(&npx.package)];
                    args.extend(npx.args.iter().cloned());
                    args.extend(self.extra_args.iter().map(|arg| (*arg).to_string()));
                    let mut resolved = AgentCommand::new(npx_path, args, cwd);
                    resolved.env = npx.env.clone();
                    resolved.env.extend(settings_env);
                    if npx.args.is_empty() {
                        resolved.managed_npm = Some((npx.package.clone(), self.bin.to_string()));
                    }
                    return Some(resolved);
                }
            }
        }

        // 3) 組み込みカタログ（レジストリが引けない・オフライン・未登録のとき）。
        let mut resolved = self.command(cwd)?;
        resolved.env.extend(settings_env);
        Some(resolved)
    }

    /// このエージェントの起動コマンドを解決する（組み込みカタログのみ）。
    /// 探索順: PATH → necoder の管理導入 → 既存 npm キャッシュ → 管理導入を予約した npx フォールバック。
    ///
    /// 設定とレジストリまで見るのは [`Self::resolve_command`]。
    pub fn command(&self, cwd: impl Into<PathBuf>) -> Option<AgentCommand> {
        let cwd = cwd.into();
        let extra: Vec<String> = self.extra_args.iter().map(|arg| arg.to_string()).collect();
        // 1) PATH の単体バイナリ
        if let Some(path) = find_in_path(self.bin) {
            return Some(AgentCommand::new(path, extra, cwd));
        }
        if let Some(command) = self.package.and_then(|package| {
            install::cached_command(package, self.bin, extra.clone(), cwd.clone())
        }) {
            return Some(command);
        }
        // 2) Zed が展開済みの npx キャッシュ（ネット不要）
        if let Some(bin) = zed_cached_agent(self.bin) {
            return Some(AgentCommand::new(bin, extra, cwd));
        }
        // 3) npx フォールバック（npm パッケージがある agent のみ。node/npx が PATH に要る）。
        //    同じ版が npx のキャッシュに在れば直接起こす。
        let package = self.package?;
        if let Some(bin) =
            npm_npx_cache_root().and_then(|cache| npx_cached_agent(&cache, package, self.bin))
        {
            return Some(AgentCommand::new(bin, extra, cwd));
        }
        let npx = find_in_path("npx")?;
        let mut args = vec!["-y".to_string(), bounded_npm_spec(package)];
        args.extend(extra);
        let mut command = AgentCommand::new(npx, args, cwd);
        command.managed_npm = Some((package.to_string(), self.bin.to_string()));
        Some(command)
    }

    /// ローカルでの導入状況（設定画面のステータス表示用）。認証状態までは見ない（＝CLI 任せ）。
    pub fn availability(&self) -> Availability {
        if find_in_path(self.bin).is_some() || zed_cached_agent(self.bin).is_some() {
            Availability::Installed
        } else if self.package.is_some() && find_in_path("npx").is_some() {
            Availability::Npx // bin は無いが npx で初回取得できる
        } else {
            Availability::Missing // bin も無く npm 外（要手動導入。例: Kimi=uv）
        }
    }

    /// vendor CLI 本体が PATH にあるか。ACP adapter の導入状態とは混同しない。
    pub fn cli_installed(&self) -> bool {
        find_in_path(self.cli_bin).is_some()
    }

    /// vendor CLI 本体の名前（PATH で探す名前）。設定の AI エージェントのページが、背景で読んだ事実
    /// （[`readiness::HostFacts`]）と突き合わせる（描画中に PATH を歩かない）。
    pub fn cli_command(&self) -> &'static str {
        self.cli_bin
    }

    /// 対話も子プロセス起動もしない軽量判定。composer の初回 render から呼ばれるため、
    /// ファイル存在と環境変数だけを見る。status/probe は明示的な背景 refresh に分離する。
    /// 設定画面の導入/ログイン後ポーリング（変化検知）もこの軽さを前提に毎秒呼ぶ。
    pub fn configured_auth_state(&self) -> AgentAuthState {
        if !self.cli_installed() {
            return AgentAuthState::SignedOut;
        }
        self.auth_state_from_traces(
            |name| env_has_any(&[name]),
            |file| {
                if file == OPENCODE_AUTH {
                    opencode_auth_exists()
                } else {
                    home_path_exists(file)
                }
            },
        )
    }

    /// ログインの跡の表（[`LoginTraces`]）。このマシンでも SSH 先でも同じ表を見る。
    pub(crate) fn login_traces(&self) -> LoginTraces {
        match self.id {
            "claude" => LoginTraces {
                ready_env: &["ANTHROPIC_API_KEY"],
                env: &[],
                files: &[".claude/.credentials.json"],
            },
            "codex" => LoginTraces {
                ready_env: &["OPENAI_API_KEY", "CODEX_ACCESS_TOKEN"],
                env: &[],
                files: &[".codex/auth.json"],
            },
            "copilot" => LoginTraces {
                ready_env: &[],
                env: &[
                    "COPILOT_GITHUB_TOKEN",
                    "GH_TOKEN",
                    "GITHUB_TOKEN",
                    "COPILOT_PROVIDER_API_KEY",
                ],
                files: &[".copilot/config.json", ".config/gh/hosts.yml"],
            },
            "qwen" => LoginTraces {
                ready_env: &[],
                env: &[
                    "DASHSCOPE_API_KEY",
                    "OPENAI_API_KEY",
                    "ANTHROPIC_API_KEY",
                    "GEMINI_API_KEY",
                ],
                files: &[".qwen/settings.json", ".qwen/.env"],
            },
            "opencode" => LoginTraces {
                ready_env: &[],
                env: &["OPENAI_API_KEY", "ANTHROPIC_API_KEY", "GEMINI_API_KEY"],
                files: &[OPENCODE_AUTH],
            },
            "kimi" => LoginTraces {
                ready_env: &[],
                env: &["KIMI_API_KEY"],
                files: &[".kimi-code/config.toml", ".kimi-code/credentials.json"],
            },
            "grok" => LoginTraces {
                ready_env: &[],
                env: &["XAI_API_KEY"],
                files: &[".grok/config.toml", ".grok/credentials.json"],
            },
            _ => LoginTraces {
                ready_env: &[],
                env: &[],
                files: &[],
            },
        }
    }

    /// 跡からログインの状態を決める（CLI の有無は見ない）。環境変数とファイルの見方は呼び手が渡す
    /// （このマシンは実物・SSH 先は [`readiness`] が読んだ事実）。
    pub(crate) fn auth_state_from_traces(
        &self,
        has_env: impl Fn(&str) -> bool,
        has_file: impl Fn(&str) -> bool,
    ) -> AgentAuthState {
        let traces = self.login_traces();
        if traces.ready_env.iter().any(|name| has_env(name)) {
            return AgentAuthState::Available;
        }
        if traces.env.iter().any(|name| has_env(name))
            || traces.files.iter().any(|file| has_file(file))
        {
            AgentAuthState::Configured
        } else {
            AgentAuthState::SignedOut
        }
    }

    /// ネット取得を発生させず、既にある ACP adapter だけを解決する。
    fn installed_command(&self, cwd: impl Into<PathBuf>) -> Option<AgentCommand> {
        let cwd = cwd.into();
        let path = find_in_path(self.bin).or_else(|| zed_cached_agent(self.bin))?;
        Some(AgentCommand::new(
            path,
            self.extra_args
                .iter()
                .map(|arg| (*arg).to_string())
                .collect(),
            cwd,
        ))
    }

    /// initialize → session/new までを短時間だけ実行する。prompt は送らないため利用料は発生せず、
    /// タイムアウト・完了のどちらでも [`host::HostProcess`] の Drop が子を kill/wait する。
    async fn probe_acp_session(&self, cwd: impl Into<PathBuf>) -> bool {
        let Some(command) = self.installed_command(cwd) else {
            return false;
        };
        probe_session(&command, Duration::from_secs(4)).await
    }

    /// 指定 host 上で **設定 → レジストリ → 組み込み**の順に解決する（remote 対応版）。
    ///
    /// remote では設定の `command` と レジストリの npm パッケージ版が効き、探索そのものは
    /// remote 側で行う（remote の認証情報は remote 側のものだけを使う原則は変えない）。
    ///
    /// 戻り値の 3 態を混ぜない: `Ok(Some)` = 見つかった / `Ok(None)` = **探せたが無い**（導入案内へ）/
    /// `Err` = **探せなかった**（SSH 再接続の失敗など。原因文をそのまま出す）。以前は `Err` も
    /// `None` に畳んでいたため、SSH が切れているだけで「claude-agent-acp が見つかりません」と
    /// 誤報していた（2026-09-08 実機）。
    pub fn resolve_command_on(
        &self,
        host: &dyn Host,
        cwd: impl Into<PathBuf>,
        settings: Option<&AgentOverride>,
        registry: Option<&registry::Registry>,
    ) -> Result<Option<AgentCommand>> {
        let cwd = cwd.into();
        if !host.is_remote() {
            return Ok(self.resolve_command(cwd, settings, registry));
        }
        let settings_env = settings.map(|s| s.env.clone()).unwrap_or_default();
        // 設定でコマンドを指定していれば remote でもそれを使う（解決は remote に任せる）。
        if let Some(command) = settings.and_then(|s| s.command.as_deref()) {
            let mut args = settings.map(|s| s.args.clone()).unwrap_or_default();
            args.extend(self.extra_args.iter().map(|arg| (*arg).to_string()));
            let mut resolved = AgentCommand::new(PathBuf::from(command), args, cwd);
            resolved.env = settings_env;
            return Ok(Some(resolved));
        }
        // レジストリの版で npx 経路を組む（remote 上の npx を使う）。binary も載せている項目でも
        // npm の版を取る（`launch()` はこのマシンの binary を先に選ぶ＝リモートの判断に使えない）。
        let registry_package = self
            .registry_id
            .and_then(|id| registry.and_then(|reg| reg.agent(id)))
            .and_then(|entry| entry.npm().cloned());
        let Some(mut resolved) = self.command_on_with_package(
            host,
            cwd,
            registry_package.as_ref().map(|npx| npx.package.as_str()),
        )?
        else {
            return Ok(None);
        };
        if let Some(npx) = registry_package {
            resolved.env.extend(npx.env);
        }
        resolved.env.extend(settings_env);
        Ok(Some(resolved))
    }

    /// 指定 host 上で agent を解決する。remote の認証情報は remote 側のものだけを使う。
    /// 戻り値の 3 態は [`Self::resolve_command_on`] と同じ。
    pub fn command_on(
        &self,
        host: &dyn Host,
        cwd: impl Into<PathBuf>,
    ) -> Result<Option<AgentCommand>> {
        self.command_on_with_package(host, cwd, None)
    }

    /// [`Self::command_on`] の本体。`package_override` はレジストリ由来の npm パッケージ
    /// （`None` = 組み込みカタログの `package` を使う）。
    fn command_on_with_package(
        &self,
        host: &dyn Host,
        cwd: impl Into<PathBuf>,
        package_override: Option<&str>,
    ) -> Result<Option<AgentCommand>> {
        let cwd = cwd.into();
        if !host.is_remote() {
            return Ok(self.command(cwd));
        }
        // ここは上の `if !host.is_remote()` で早期 return した後＝**必ずリモート（Linux）**。
        let resolve = |binary: &str| find_on_remote(host, &cwd, binary);
        let extra: Vec<String> = self.extra_args.iter().map(|arg| arg.to_string()).collect();
        if let Some(path) = resolve(self.bin)? {
            return Ok(Some(AgentCommand::new(path, extra, cwd)));
        }
        let Some(package) = package_override.or(self.package) else {
            return Ok(None);
        };
        let Some(npx) = resolve("npx")? else {
            return Ok(None);
        };
        let mut args = vec!["-y".to_string(), bounded_npm_spec(package)];
        args.extend(extra);
        Ok(Some(AgentCommand::new(npx, args, cwd)))
    }
}

/// リモートで `command -v` して実行ファイルのパスを引く（`Ok(None)` = 探せたが無い）。
///
/// リモートは**必ず Linux** なので `sh` で正しい。`cfg!(windows)` で `cmd.exe` に振ってはいけない
/// （Windows クライアントからリモート Linux へ cmd.exe を送ることになる・WINDOWS-PORT.md §D3）。
///
/// `command -v` は読み取り専用なので **再送可**で送る。切断直後の 1 発目は「送ったが結果
/// 不明」で接続が張り直されるが、非冪等扱いだとそこで失敗して次の候補（npx）へ落ちていた。
fn find_on_remote(host: &dyn Host, cwd: &Path, binary: &str) -> Result<Option<PathBuf>> {
    let output = host
        .run_command_retry_safe(&CommandSpec::new("sh", cwd).args([
            "-lc".to_string(),
            format!("command -v -- {}", shell_word(binary)),
        ]))
        .with_context(|| format!("remote で {binary} を探せない"))?;
    Ok(output
        .success()
        .then(|| PathBuf::from(String::from_utf8_lossy(&output.stdout).trim().to_string())))
}

/// npm の指定を**完全一致ピンから上限つき範囲へ**変える（`pkg@1.2.3` → `pkg@0.0.0 - 1.2.3`）。
///
/// 完全一致で固定すると、npm の `min-release-age` を設定している環境では**公開直後の版が
/// 入らない**（その版は「新しすぎる」と拒否され、代わりに落とせる版も指定されていない）。
/// 上限だけ決めておけば、npm が条件を満たす中で最新の版を選べる。
///
/// `<=1.2.3` ではなく**ハイフン記法**なのは Windows のため — `npm.cmd` を PowerShell 経由で
/// 起動すると `<` が入力リダイレクトとして食われる。
///
/// 版を含まない指定（`opencode-ai` ＝常に最新）と、scope 付きパッケージ名の先頭 `@` は触らない。
fn bounded_npm_spec(package: &str) -> String {
    // 先頭の `@` は scope であって版の区切りではない（`@scope/name@1.2.3`）。
    let Some(separator) = package.rfind('@').filter(|index| *index > 0) else {
        return package.to_string();
    };
    let (name, version) = package.split_at(separator);
    let version = &version[1..];
    // 版が空、または既に範囲/タグ指定なら触らない（上限を二重に付けない）。
    if version.is_empty() || !version.starts_with(|c: char| c.is_ascii_digit()) {
        return package.to_string();
    }
    format!("{name}@0.0.0 - {version}")
}

async fn probe_session(command: &AgentCommand, timeout: Duration) -> bool {
    let mut spec = CommandSpec::new(command.path.to_string_lossy(), &command.cwd)
        .args(command.args.clone())
        .envs(command.env.clone());
    // 起動と同じ見方で確かめる（無いファイルを指す指定は使わない）。知らせるのは起動の時だけ。
    ignore_missing_claude_executable(LocalHost::shared().as_ref(), command, &mut spec);
    let mut process = match LocalHost::shared().spawn_process(&spec) {
        Ok(process) => process,
        Err(_) => return false,
    };
    let stdin = match process.take_stdin() {
        Ok(stdin) => stdin,
        Err(_) => return false,
    };
    let stdout = match process.take_stdout() {
        Ok(stdout) => stdout,
        Err(_) => return false,
    };
    let transport = acp::ByteStreams::new(
        blocking::Unblock::new(stdin),
        blocking::Unblock::new(stdout),
    );
    let cwd = command.cwd.clone();
    let probe = FutureExt::fuse(acp::Client.builder().connect_with(
        transport,
        async move |connection| {
            connection
                .send_request(initialize_request())
                .block_task()
                .await?;
            connection
                .send_request(v1::NewSessionRequest::new(&cwd))
                .block_task()
                .await?;
            Ok::<(), acp::Error>(())
        },
    ));
    let deadline = FutureExt::fuse(async_io::Timer::after(timeout));
    futures::pin_mut!(probe, deadline);
    futures::select! {
        result = probe => result.is_ok(),
        _ = deadline => false,
    }
}

fn env_has_any(names: &[&str]) -> bool {
    names
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

fn home_path_exists(relative: impl AsRef<Path>) -> bool {
    paths::home_dir().is_some_and(|home| home.join(relative).exists())
}

fn opencode_auth_exists() -> bool {
    let path = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| paths::home_dir().map(|home| home.join(".local/share")))
        .map(|root| root.join("opencode/auth.json"));
    path.and_then(|path| std::fs::metadata(path).ok())
        .is_some_and(|metadata| metadata.is_file() && metadata.len() > 2)
}

fn command_succeeds(binary: &str, args: &[&str]) -> bool {
    let Some(path) = find_in_path(binary) else {
        return false;
    };
    let mut child = match child_process::command(path)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return false,
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(None) | Err(_) => {
                let _kill = child.kill();
                let _wait = child.wait();
                return false;
            }
        }
    }
}

fn shell_word(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Zed の npx キャッシュ置き場の候補（`<root>/node/cache/_npx`）。
///
/// **これは Zed 自身のディレクトリ規約**なので necoder の `paths` crate は使わない（別アプリの置き場）。
/// 版やプラットフォームで揺れるため、存在するものを順に試す。mac の従来パスを必ず先頭に置く
/// ＝mac では当たった時点で従来と同じ結果になる（WINDOWS-PORT.md §D8）。
/// npm の npx キャッシュ（`~/.npm/_npx`）の場所。`npm_config_cache` があればそちら。
fn npm_npx_cache_root() -> Option<PathBuf> {
    if let Some(cache) = std::env::var_os("npm_config_cache") {
        return Some(PathBuf::from(cache).join("_npx"));
    }
    Some(paths::home_dir()?.join(".npm/_npx"))
}

/// `npx -y <package>@<version>` が**既に入れてある**アダプタの実行ファイル。
///
/// `npx` 経由で起こすと、`npm exec` のプロセスがエージェントの親として生き続ける（実測 48 MB/本・
/// 起動のたびに依存解決で 1 秒前後）。同じ物がキャッシュに在るなら直接起こせば、その両方が要らない。
///
/// 使うのは**指定された版とちょうど同じ版**が入っている時だけ。「上限以下なら何でも」にすると、
/// レジストリが版を上げても古いキャッシュを使い続けて更新されなくなる（無ければ従来どおり npx に
/// 任せる＝npx が新しい版を入れ、次の起動からはそれを直接使う）。
/// Windows は `.cmd` のラッパー経由になるので対象外（従来どおり npx）。
fn npx_cached_agent(cache_root: &Path, package: &str, bin: &str) -> Option<PathBuf> {
    if cfg!(windows) {
        return None;
    }
    // 先頭の `@` は scope。版の区切りは最後の `@`。
    let separator = package.rfind('@').filter(|index| *index > 0)?;
    let (name, version) = (&package[..separator], &package[separator + 1..]);
    if version.is_empty() || !version.starts_with(|c: char| c.is_ascii_digit()) {
        return None; // 範囲やタグ指定は「どの版か」が決まらない
    }
    for entry in std::fs::read_dir(cache_root).ok()?.flatten() {
        let modules = entry.path().join("node_modules");
        let manifest = modules.join(name).join("package.json");
        let installed = std::fs::read_to_string(&manifest)
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .and_then(|json| json.get("version")?.as_str().map(str::to_string));
        let candidate = modules.join(".bin").join(bin);
        if installed.as_deref() == Some(version) && candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

fn zed_npx_cache_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(home) = paths::home_dir() {
        roots.push(home.join("Library/Application Support/Zed")); // macOS（従来）
        roots.push(home.join(".local/share/zed")); // Linux
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        roots.push(PathBuf::from(local).join("Zed")); // Windows
    }
    roots
        .into_iter()
        .map(|root| root.join("node/cache/_npx"))
        .collect()
}

/// Zed の npx キャッシュから指定 `.bin/<name>` を探す。node シェバングなので node が PATH に要る。
/// `<cache>/<hash>/node_modules/.bin/<name>`。
fn zed_cached_agent(bin: &str) -> Option<PathBuf> {
    for cache in zed_npx_cache_roots() {
        let Ok(entries) = std::fs::read_dir(&cache) else {
            continue;
        };
        for entry in entries.flatten() {
            let candidate = entry.path().join("node_modules/.bin").join(bin);
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    None
}

/// PATH からバイナリを探す。
pub fn find_in_path(binary: &str) -> Option<PathBuf> {
    // 解決規則は host に集約している。**Windows は拡張子込みでないと見つからない**
    // （ACP の `claude` は Windows では `claude.cmd`）ので、ここで素朴に join してはいけない。
    host::find_in_path(binary)
}

/// 我々（クライアント）の能力を広告する initialize リクエスト。
/// **設定オプション（モデル・思考レベル）** を受け取るには config_options 能力の広告が要る
/// （広告しないとエージェントが `config_options` を送ってこないことがある）。
fn initialize_request() -> v1::InitializeRequest {
    v1::InitializeRequest::new(ProtocolVersion::V1)
        // 我々が誰か（クライアント名 = necoder）をプロトコルの正規経路で伝える。system/user prompt に
        // 「necoder から使われている」と埋め込むのは筋が悪い（Zed もやっていない）。clientInfo が正。
        .client_info(v1::Implementation::new("necoder", env!("CARGO_PKG_VERSION")).title("necoder"))
        .client_capabilities(
            v1::ClientCapabilities::new()
                .session(
                    v1::ClientSessionCapabilities::new().config_options(
                        v1::SessionConfigOptionsCapabilities::new()
                            .boolean(v1::BooleanConfigOptionCapabilities::new()),
                    ),
                )
                // Elicitation（選択肢付き質問）の form モードに対応する旨を広告する。広告しないと
                // エージェントは選択肢 UI を出してこない。unstable API（feature 有効時のみ型が在る）。
                .elicitation(
                    v1::ElicitationCapabilities::new().form(v1::ElicitationFormCapabilities::new()),
                ),
        )
}

/// ACP の `SessionConfigOption` 群を UI 非依存の [`ConfigOption`] へ簡約する（select と boolean）。
fn map_config_options(options: &[v1::SessionConfigOption]) -> Vec<ConfigOption> {
    options.iter().filter_map(map_config_option).collect()
}

fn map_config_option(option: &v1::SessionConfigOption) -> Option<ConfigOption> {
    let category = match &option.category {
        Some(v1::SessionConfigOptionCategory::Model) => ConfigCategory::Model,
        Some(v1::SessionConfigOptionCategory::ThoughtLevel) => ConfigCategory::ThoughtLevel,
        Some(v1::SessionConfigOptionCategory::Mode) => ConfigCategory::Mode,
        _ => ConfigCategory::Other,
    };
    let choice = |option: &v1::SessionConfigSelectOption| ConfigChoice {
        value_id: option.value.to_string(),
        name: option.name.clone(),
        description: option.description.clone(),
    };
    let kind = match &option.kind {
        v1::SessionConfigKind::Select(select) => ConfigKind::Select {
            current: select.current_value.to_string(),
            choices: match &select.options {
                v1::SessionConfigSelectOptions::Ungrouped(options) => {
                    options.iter().map(choice).collect()
                }
                v1::SessionConfigSelectOptions::Grouped(groups) => groups
                    .iter()
                    .flat_map(|group| group.options.iter().map(choice))
                    .collect(),
                _ => Vec::new(),
            },
        },
        // initialize で boolean の受け取りを広告している（[`initialize_request`]）ので、Fast mode は
        // select の on / off ではなく boolean で届く。
        v1::SessionConfigKind::Boolean(boolean) => ConfigKind::Boolean {
            current: boolean.current_value,
        },
        // まだ知らない種類（将来の自由入力など）は出さない＝送れない値を作らない。
        _ => return None,
    };
    Some(ConfigOption {
        config_id: option.id.to_string(),
        name: option.name.clone(),
        description: option.description.clone(),
        category,
        kind,
    })
}

/// セッションを開いた直後に合わせる希望 1 つ（[`SessionPreferences`]）。
enum ConfigWish<'a> {
    /// モデル・思考量（表示名 or value_id・大文字小文字無視）。
    Category(ConfigCategory, &'a str),
    /// その他の設定（ACP の config_id と保存した値）。
    Stored(&'a str, &'a str),
}

/// [`find_config_choice`] / [`find_stored_config`] の結果: どの設定のどの値を送るか、既に current かどうか。
struct PreferredConfig {
    config_id: String,
    value: ConfigValue,
    /// エージェントの current が既にこの値（＝送る必要が無い）。
    is_current: bool,
}

/// スレッドの希望（表示名 or value_id・大文字小文字無視）を、エージェントの広告一覧から引く。
/// 該当カテゴリの広告が無い / 選択肢に無いなら `None`（＝エージェント既定のまま）。
fn find_config_choice(
    configs: &[ConfigOption],
    category: ConfigCategory,
    desired: &str,
) -> Option<PreferredConfig> {
    let config = configs.iter().find(|config| config.category == category)?;
    let choice = config.choices().iter().find(|choice| {
        choice.name.eq_ignore_ascii_case(desired) || choice.value_id.eq_ignore_ascii_case(desired)
    })?;
    let value = ConfigValue::Id(choice.value_id.clone());
    Some(PreferredConfig {
        config_id: config.config_id.clone(),
        is_current: value == config.current(),
        value,
    })
}

/// モデル・思考量・権限モードの外の設定（[`ConfigCategory::Other`]）の希望（ACP の config_id と保存した
/// 値）を広告から引く。広告に無い設定・種類の合わない値（select に `true` 等）・選択肢に無い value_id は
/// `None`（送らない）。
fn find_stored_config(
    configs: &[ConfigOption],
    config_id: &str,
    stored: &str,
) -> Option<PreferredConfig> {
    let config = configs
        .iter()
        .find(|config| config.config_id == config_id && config.category == ConfigCategory::Other)?;
    let value = config.value_from_stored(stored)?;
    Some(PreferredConfig {
        config_id: config.config_id.clone(),
        is_current: value == config.current(),
        value,
    })
}

/// ACP ハンドシェイク（initialize）応答の上限。これを超えたら「エージェントが無言でハング」とみなし、
/// 無限に待ち続けず**エラーを返す**（＝チャットに「エラー: …」として出て、無言のスピナー継続が断てる）。
/// ローカル起動の initialize は通常 1〜3 秒だが、自己展開するバイナリの初回は長い（Antigravity の
/// `agy_acp_server` 1.4.5 は arm64 の Mac で 25 秒・2 回目以降は 3〜6 秒・2026-11-04 実測）。遅いマシンの
/// 初回を落とさないよう 60 秒。プロセスが即死した場合は stdout の EOF で即エラーになる（この
/// timeout は**プロセスが生きたまま応答しない“真の無言ハング”専用**の最後の砦）。
const HANDSHAKE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// ログイン 1 回の上限（ブラウザで操作する人を待つ。放置された `authenticate` を残さない）。
const LOGIN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// ログイン中に標準エラーの URL を見に行く間隔。
const LOGIN_URL_POLL: Duration = Duration::from_millis(300);

/// ACP の `auth_required`（`-32000`）か。
fn is_auth_required(error: &acp::Error) -> bool {
    error.code == acp::ErrorCode::AuthRequired
}

/// `initialize` の広告を UI の言葉へ。ACP の `agent` 型（`authenticate` で進める方式）だけを拾う。
/// `terminal` / `env_var` は `clientCapabilities.auth` で受けると言っていないので来ない前提。
fn auth_choices(methods: &[v1::AuthMethod]) -> Vec<AuthChoice> {
    methods
        .iter()
        .map(|method| AuthChoice {
            id: method.id().to_string(),
            name: method.name().to_string(),
        })
        .collect()
}

/// ログインが通らなかった理由の短い文。Antigravity のように `data.message` に手順を書くエージェントが
/// あるので、そちらを優先する（`Display` は data を JSON のまま繋げるので画面に向かない）。
fn auth_failure_text(error: &acp::Error) -> String {
    error
        .data
        .as_ref()
        .and_then(|data| data.get("message"))
        .and_then(|message| message.as_str())
        .filter(|message| !message.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| error.to_string())
}

/// ログインの結果。
enum LoginOutcome {
    /// 通った。
    Completed,
    /// 通らなかった（理由つき）。UI は方式を選び直せる。
    Failed(String),
    /// UI が送信路を捨てた（やめた・スレッドを閉じた）。
    Abandoned,
}

/// ログイン待ちの間に届いたコマンドの扱い。設定の変更は後で効かせ、prompt は捨てて UI へ返す。
fn hold_command_during_login(
    command: SessionCommand,
    pending: &mut std::collections::VecDeque<SessionCommand>,
    choices: &[AuthChoice],
    event_tx: &mpsc::UnboundedSender<AgentEvent>,
) {
    match command {
        SessionCommand::Prompt(_) | SessionCommand::PromptWithImages { .. } => {
            event_tx
                .unbounded_send(AgentEvent::AuthRequired {
                    choices: choices.to_vec(),
                    detail: None,
                })
                .ok();
        }
        SessionCommand::Steer { id, .. } => {
            event_tx
                .unbounded_send(AgentEvent::Steered {
                    id,
                    outcome: SteerOutcome::TurnOver,
                })
                .ok();
        }
        // ターンが無いので畳む物も無い。別のログインの要求は今のログインが終わるまで受けない。
        SessionCommand::Cancel | SessionCommand::Authenticate(_) => {}
        other => pending.push_back(other),
    }
}

/// `authenticate` を 1 回送って結果を待つ。OAuth はブラウザの人を待つので長く、その間も UI が送信路を
/// 捨てたら抜ける。URL はエージェントが標準エラーに出す（Antigravity は「Open the following link…」）。
/// 始める前から標準エラーにあった URL は出さない。標準エラーは URL だけを取り出し、他は画面へ出さない。
async fn run_login(
    connection: &acp::ConnectionTo<acp::Agent>,
    method_id: String,
    stderr: &host::StderrTail,
    choices: &[AuthChoice],
    command_rx: &mut mpsc::UnboundedReceiver<SessionCommand>,
    pending: &mut std::collections::VecDeque<SessionCommand>,
    event_tx: &mpsc::UnboundedSender<AgentEvent>,
) -> std::result::Result<LoginOutcome, acp::Error> {
    use futures::future::FutureExt as _;
    let mut shown_url = setup::login_url(&stderr.lines().join("\n"));
    let response = connection
        .send_request(v1::AuthenticateRequest::new(method_id))
        .block_task()
        .fuse();
    let deadline = FutureExt::fuse(async_io::Timer::after(LOGIN_TIMEOUT));
    futures::pin_mut!(response, deadline);
    loop {
        let poll = FutureExt::fuse(async_io::Timer::after(LOGIN_URL_POLL));
        let command = command_rx.next().fuse();
        futures::pin_mut!(poll, command);
        futures::select_biased! {
            result = response => {
                return match result {
                    Ok(_) => Ok(LoginOutcome::Completed),
                    Err(error) if acp::is_incoming_transport_closed(&error) => Err(error),
                    Err(error) => Ok(LoginOutcome::Failed(auth_failure_text(&error))),
                };
            }
            _ = deadline => {
                return Ok(LoginOutcome::Failed(format!(
                    "{} 分以内にログインが終わりませんでした",
                    LOGIN_TIMEOUT.as_secs() / 60
                )));
            }
            command = command => match command {
                Some(command) => hold_command_during_login(command, pending, choices, event_tx),
                None => return Ok(LoginOutcome::Abandoned),
            },
            _ = poll => {
                let url = setup::login_url(&stderr.lines().join("\n"));
                if url.is_some() && url != shown_url {
                    shown_url = url.clone();
                    if let Some(url) = url {
                        event_tx.unbounded_send(AgentEvent::AuthLoginUrl(url)).ok();
                    }
                }
            }
        }
    }
}

/// セッションを開く前に `auth_required` を受けた時: 方式を UI へ見せ、ログインが通るまで待つ。
/// `true` = 通ったので開き直す。`false` = UI が送信路を捨てた。
async fn wait_for_login(
    connection: &acp::ConnectionTo<acp::Agent>,
    detail: Option<String>,
    stderr: &host::StderrTail,
    choices: &[AuthChoice],
    command_rx: &mut mpsc::UnboundedReceiver<SessionCommand>,
    pending: &mut std::collections::VecDeque<SessionCommand>,
    event_tx: &mpsc::UnboundedSender<AgentEvent>,
) -> std::result::Result<bool, acp::Error> {
    event_tx
        .unbounded_send(AgentEvent::AuthRequired {
            choices: choices.to_vec(),
            detail,
        })
        .ok();
    while let Some(command) = command_rx.next().await {
        let SessionCommand::Authenticate(method_id) = command else {
            hold_command_during_login(command, pending, choices, event_tx);
            continue;
        };
        match run_login(
            connection, method_id, stderr, choices, command_rx, pending, event_tx,
        )
        .await?
        {
            LoginOutcome::Completed => return Ok(true),
            LoginOutcome::Abandoned => return Ok(false),
            LoginOutcome::Failed(reason) => {
                event_tx
                    .unbounded_send(AgentEvent::AuthRequired {
                        choices: choices.to_vec(),
                        detail: Some(reason),
                    })
                    .ok();
            }
        }
    }
    Ok(false)
}

/// ACP リクエスト `future` を [`HANDSHAKE_TIMEOUT`] 付きで待つ薄いラッパ（各ハンドシェイクの入口）。
async fn with_handshake_timeout<T>(
    label: &str,
    future: impl std::future::Future<Output = std::result::Result<T, acp::Error>>,
) -> std::result::Result<T, acp::Error> {
    with_timeout(HANDSHAKE_TIMEOUT, label, future).await
}

/// `future` を `timeout` 付きで待つ。時間切れなら無言ハングを表す `acp::Error`（closure の戻り型＝
/// `Result<_, acp::Error>` に合わせるので、呼び出し側の `?` / `.context()` はそのまま効く）。理由は
/// `message` に直接入れる＝UI（`AgentEvent::Failed`）へ「エラー: … が N 秒応答しません」と素直に出る。
/// タイマは stdio と同じ `blocking` プールで寝るスレッド＝新規依存なし・ACP の実行ランタイム非依存。
/// `timeout` を引数にするのはテストから短い値を渡し、30 秒待たずに挙動を検証できるようにするため。
async fn with_timeout<T>(
    timeout: std::time::Duration,
    label: &str,
    future: impl std::future::Future<Output = std::result::Result<T, acp::Error>>,
) -> std::result::Result<T, acp::Error> {
    use futures::future::{select, Either};
    let timer = blocking::unblock(move || std::thread::sleep(timeout));
    futures::pin_mut!(future, timer);
    match select(future, timer).await {
        Either::Left((result, _timer)) => result,
        Either::Right(((), _future)) => Err(acp::Error::new(
            i32::from(acp::ErrorCode::InternalError),
            format!(
                "{label} が {} 秒応答しません（エージェントの無言ハング）",
                timeout.as_secs()
            ),
        )),
    }
}

/// [`probe_providers`] の結果（`providers/list` の応答をそのまま持つ）。
#[derive(Debug, Clone, PartialEq)]
pub struct ProvidersProbe {
    /// `agentCapabilities.providers` を広告したか（`false` なら list / set は送っていない）。
    pub advertised: bool,
    /// `providers/set` の前の `providers/list`。
    pub before: serde_json::Value,
    /// `providers/set` の後の `providers/list`。
    pub after: serde_json::Value,
}

/// 実アダプタの確かめ（issue #38 H3）: initialize → `providers/list` → `providers/set` → `providers/list`
/// だけを送る。**セッションは開かず prompt も送らない**（API へは何も行かない）。手元だけ。
pub async fn probe_providers(
    command: &AgentCommand,
    route: &connections::ProviderRoute,
) -> Result<ProvidersProbe> {
    let spec = CommandSpec::new(command.path.to_string_lossy(), &command.cwd)
        .args(command.args.clone())
        .envs(command.env.clone());
    let mut process = LocalHost::shared()
        .spawn_process(&spec)
        .with_context(|| format!("ACP agent を起動できない: {}", command.path.display()))?;
    let transport = acp::ByteStreams::new(
        blocking::Unblock::new(process.take_stdin()?),
        blocking::Unblock::new(process.take_stdout()?),
    );
    let route = route.clone();
    let probe = acp::Client
        .builder()
        .connect_with(transport, async move |connection| {
            let initialized = with_handshake_timeout(
                "ACP initialize",
                connection.send_request(initialize_request()).block_task(),
            )
            .await?;
            if initialized.agent_capabilities.providers.is_none() {
                return Ok(ProvidersProbe {
                    advertised: false,
                    before: serde_json::Value::Null,
                    after: serde_json::Value::Null,
                });
            }
            let list = async || {
                with_handshake_timeout(
                    "ACP providers/list",
                    connection
                        .send_request(acp::UntypedMessage::new(
                            "providers/list",
                            v1::ListProvidersRequest::new(),
                        )?)
                        .block_task(),
                )
                .await
            };
            let before = list().await?;
            set_provider(&connection, &route).await?;
            let after = list().await?;
            Ok(ProvidersProbe {
                advertised: true,
                before,
                after,
            })
        })
        .await
        .context("providers/* の確かめに失敗");
    drop(process);
    probe
}

/// エージェントを起動し、ACP の initialize ハンドシェイクまで行う。
/// 返り値は初期化応答（プロトコル版・エージェント能力）。session/prompt はこの接続に積んでいく（M4 継続）。
pub async fn connect_and_initialize(command: &AgentCommand) -> Result<v1::InitializeResponse> {
    let mut child = child_process::command(&command.path)
        .args(&command.args)
        .current_dir(&command.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit()) // エージェントのログは我々の stderr へ（検証しやすく）
        .spawn()
        .with_context(|| {
            format!(
                "claude-agent-acp を起動できない: {}",
                command.path.display()
            )
        })?;

    let stdin = child.stdin.take().context("子プロセスの stdin が無い")?;
    let stdout = child.stdout.take().context("子プロセスの stdout が無い")?;
    // 同期パイプを futures の AsyncWrite / AsyncRead へ（ACP crate 自身の stdio と同じ blocking::Unblock 手法）
    let transport = acp::ByteStreams::new(
        blocking::Unblock::new(stdin),
        blocking::Unblock::new(stdout),
    );

    let response = acp::Client
        .builder()
        .connect_with(transport, async |connection| {
            with_handshake_timeout(
                "ACP initialize",
                connection.send_request(initialize_request()).block_task(),
            )
            .await
        })
        .await
        .context("ACP initialize に失敗")?;

    Ok(response)
}

/// エージェントを起動し、initialize → 新規セッション → 1 プロンプト送信 → 応答テキストを集約して返す。
/// 1 回で完結する非ストリーミング版（毎回プロセスを起動する簡易実装）。パネルはこれを GPUI の
/// バックグラウンドタスクで呼び、結果を transcript に流す。ストリーミング（`read_update` の逐次反映）は継続。
pub async fn prompt_once(command: &AgentCommand, prompt: &str) -> Result<String> {
    let mut child = child_process::command(&command.path)
        .args(&command.args)
        .current_dir(&command.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| {
            format!(
                "claude-agent-acp を起動できない: {}",
                command.path.display()
            )
        })?;

    let stdin = child.stdin.take().context("子プロセスの stdin が無い")?;
    let stdout = child.stdout.take().context("子プロセスの stdout が無い")?;
    let transport = acp::ByteStreams::new(
        blocking::Unblock::new(stdin),
        blocking::Unblock::new(stdout),
    );

    // クロージャは 'static になり得るよう所有データを move する（借用を持ち込まない）。
    let prompt = prompt.to_string();
    let cwd = command.cwd.clone();
    let result = acp::Client
        .builder()
        .connect_with(transport, async move |connection| {
            with_handshake_timeout(
                "ACP initialize",
                connection.send_request(initialize_request()).block_task(),
            )
            .await?;
            let mut session = connection
                .build_session(&cwd)
                .block_task()
                .start_session()
                .await?;
            session.send_prompt(prompt)?;
            session.read_to_string().await
        })
        .await
        .context("ACP prompt に失敗");

    // 後始末: 子プロセスを終了して回収する。既に終了済みなら kill は失敗する（想定内）。
    let _killed = child.kill();
    if let Err(error) = child.wait() {
        eprintln!("claude-agent-acp の回収に失敗: {error}");
    }
    result
}

/// セッション起動時にエージェントへ合わせておく「スレッドの希望」（権限モード・モデル・思考量）。
///
/// UI からの後追いコマンド（[`SessionCommand::SetMode`] / [`SessionCommand::SetConfig`]）は遅延起動
/// では **最初の Prompt の後ろ**にキューへ並び、ターン中は deferred に積まれる＝初回ターンには効かない。
/// [`run_session_on`] は `session/new` 直後・最初の prompt を読む前にこれを適用し、適用後の状態を
/// [`AgentEvent::Modes`] / [`AgentEvent::Configs`] として UI へ流す（UI 側の照合が一致し二重送信しない）。
/// 各値は表示名 or id（大文字小文字無視）。エージェントが広告していなければ黙って既定のままにする。
#[derive(Debug, Clone, Default)]
pub struct SessionPreferences {
    /// `auth_required` の時に [`AgentEvent::AuthRequired`] を流し、UI のログインを待つ。`false` は
    /// 待つ相手がいない呼び手（検証用の例など）向けで、従来どおり失敗で戻る。
    pub login_prompt: bool,
    /// 権限モード（`session/set_mode`）。
    pub mode: Option<String>,
    /// モデル（`session/set_config_option`・category = Model）。
    pub model: Option<String>,
    /// 思考レベル / effort（`session/set_config_option`・category = ThoughtLevel）。
    pub effort: Option<String>,
    /// モデル・思考量の外の設定（Fast mode 等・`session/set_config_option`）。`(ACP の config_id,
    /// 保存した値)` で、値は select なら value_id・boolean なら `true` / `false`（[`ConfigValue::to_stored`]）。
    /// モデルの後に合わせる（モデルを変えると Fast mode の有無が変わるため）。広告に無い物は送らない。
    pub options: Vec<(String, String)>,
    /// 前回このスレッドが使っていた ACP セッション id（[`AgentEvent::SessionStarted`] で控えたもの）。
    /// エージェントが `loadSession` を広告していれば `session/load` で会話を引き継ぐ。広告が無い・
    /// 引き継ぎに失敗した場合は黙って新規セッションにする（SSH 切断・再起動からの復帰・2026-09-08）。
    pub resume: Option<String>,
    /// `/fork` の元のセッション id。`resume` より優先する。
    pub fork: Option<String>,
    /// このセッションでエージェントへ渡す MCP サーバ（解決済み・[`mcp::resolve`] の結果）。
    /// **ACP では渡さない限りエージェントから MCP は 1 つも見えない** — エージェント側の
    /// 設定ファイルに登録してあっても、セッションには出てこない（`mcp` モジュール冒頭）。
    pub mcp_servers: Vec<mcp::McpServerConfig>,
    /// セッションの作り方のプリセット（Chat モード・`docs/CHAT.md` §5）。`session/new` と
    /// `session/load` の**両方**に同じ `_meta` を載せる — 片方だけだと再開した会話から設定が抜ける。
    pub preset: preset::SessionPreset,
    /// `session/load` が再生する履歴を [`AgentEvent::HistoryReplayed`] として渡す（O15）。
    /// エージェント側の過去の会話（CLI で作った物など）を necoder で開いた時だけ立てる。普段の再開は
    /// transcript が DB に在るので、再生は捨てる（二重に載せない）。
    pub replay_history: bool,
    /// このセッションに渡す接続（issue #38 H3・[`connections`]）。`providers/set` で渡せる物は
    /// `session/new` / `session/load` の前に送り、それ以外は起動時の env で渡す。`None` = エージェント
    /// 自身のログインのまま。
    pub connection: Option<connections::ConnectionLaunch>,
}

/// **常駐セッション + 逐次ストリーミング**。エージェントを起動して 1 セッションを開き、`prompt_rx` から
/// 届く各 prompt を送っては `session/update` を [`AgentEvent`] に簡約して `event_tx` へ逐次流す。
/// `prompt_rx` が閉じる（＝送信ハンドルが全て drop）まで常駐し、プロセス・セッションを保持する
/// （同一スレッド内は文脈が続く）。ターン境界は `StopReason` = [`AgentEvent::TurnEnded`]。
pub async fn run_session(
    command: AgentCommand,
    preferences: SessionPreferences,
    command_rx: mpsc::UnboundedReceiver<SessionCommand>,
    event_tx: mpsc::UnboundedSender<AgentEvent>,
) -> Result<()> {
    run_session_on(
        LocalHost::shared(),
        command,
        preferences,
        command_rx,
        event_tx,
    )
    .await
}

/// 指定 host 上の常駐 ACP セッション。remote filesystem と agent process を同居させる。
///
/// `preferences` はスレッドが望む権限モード・モデル・思考量（表示名 or id・大文字小文字無視）。
/// **最初の prompt を読む前に**エージェントへ適用する — 遅延起動では UI からの
/// `SetMode` / `SetConfig` コマンドが Prompt の後ろに並ぶため、ここで合わせないと初回ターンが
/// エージェント既定のモード・モデルで走ってしまう（bypass が効かない元凶・JOURNAL 2026-08-28。
/// 「ピルは Opus なのに初回だけ Fable が答える」も同じ構造・2026-09-07）。
pub async fn run_session_on(
    host: Arc<dyn Host>,
    command: AgentCommand,
    mut preferences: SessionPreferences,
    mut command_rx: mpsc::UnboundedReceiver<SessionCommand>,
    event_tx: mpsc::UnboundedSender<AgentEvent>,
) -> Result<()> {
    let command = if !host.is_remote() && command.managed_npm.is_some() {
        blocking::unblock(move || install::prepare(command)).await
    } else {
        command
    };
    // リポジトリの `.necoder/task.env`。接続のキーを渡すセッションでは、宛先・通信路・差し込むコードを
    // 変える変数を読まない（読むとキーを横取りできる・`connections::guarded_from_task_env`）。
    let mut task_env = host::task_environment(host.as_ref(), &command.cwd)?;
    if preferences.connection.is_some() {
        let mut dropped: Vec<String> = task_env
            .keys()
            .filter(|name| connections::guarded_from_task_env(name))
            .cloned()
            .collect();
        dropped.sort();
        for name in &dropped {
            task_env.remove(name);
        }
        if !dropped.is_empty() {
            event_tx
                .unbounded_send(AgentEvent::TaskEnvSkipped(dropped))
                .ok();
        }
    }
    // 接続の渡し方（issue #38 H3）。`providers/set` で渡せる接続は、まず env 無しで起こす（アダプタの
    // プロセスの env にキーを置かない。アダプタは受け取った宛先とキーを Claude Code 本体の env と設定へ
    // 入れるので、リポジトリの `.claude/settings.json` の env より強い）。広告しない古いアダプタだったら、
    // env を足して 1 回だけ起こし直す。
    let mut route = match &preferences.connection {
        Some(connection) if connection.provider.is_some() => ConnectionRoute::Providers,
        Some(_) => ConnectionRoute::Env,
        None => ConnectionRoute::None,
    };
    // コネクタが使えずに起こし直した回数と、次の起動で最初に流す指示（[`Attempt::Restart`]）。
    let mut restarts = 0;
    let mut pending = std::collections::VecDeque::new();
    loop {
        let attempt = run_session_attempt(
            &host,
            &command,
            &task_env,
            &preferences,
            route,
            AttemptStart {
                pending: std::mem::take(&mut pending),
                restarts,
            },
            &mut command_rx,
            &event_tx,
        )
        .await?;
        match attempt {
            Attempt::Finished => return Ok(()),
            Attempt::Restart {
                session_id,
                pending: carried,
            } => {
                restarts += 1;
                // 開いた複製を読み直す（もう一度 fork すると複製がもう 1 つ増える）。
                preferences.resume = Some(session_id);
                preferences.fork = None;
                pending = carried;
            }
            Attempt::NeedsEnv => {
                eprintln!(
                    "{} は providers/set を広告しない。接続を環境変数で渡して起こし直す",
                    command.path.display()
                );
                route = ConnectionRoute::Env;
            }
        }
    }
}

/// 接続の渡し方（[`run_session_on`] の 1 回の起動ごと）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConnectionRoute {
    /// 接続なし（エージェント自身のログイン）。
    None,
    /// `providers/set`（広告しなければ [`Attempt::NeedsEnv`] で戻る）。
    Providers,
    /// 起動時の環境変数。
    Env,
}

/// 1 回の起動の終わり方。
enum Attempt {
    /// セッションが終わった（UI が送信路を捨てた・切れた）。
    Finished,
    /// `providers/set` を広告しないエージェントだった（セッションは開いていない）。env で起こし直す。
    NeedsEnv,
    /// コネクタが 1 つも使えなかった。`session_id` を `session/load` で引き継いで起こし直し、
    /// `pending`（送り直す指示 + ターン中に届いた設定の変更）を最初に流す。
    Restart {
        session_id: String,
        pending: std::collections::VecDeque<SessionCommand>,
    },
}

/// `providers/set` を送る（`session/new` / `session/load` の前・issue #38 H3）。Rust の ACP crate が
/// 要求の型を持たないので、スキーマの型で組んだ params を `UntypedMessage` で送る。断られたら、呼び手は
/// セッションを開かずに [`connections::ProviderRejected`] で戻る（黙ってエージェント自身のログインで
/// 走らせない）。
async fn set_provider(
    connection: &acp::ConnectionTo<acp::Agent>,
    route: &connections::ProviderRoute,
) -> std::result::Result<(), acp::Error> {
    let message = acp::UntypedMessage::new("providers/set", route.set_request())?;
    with_handshake_timeout(
        "ACP providers/set",
        connection.send_request(message).block_task(),
    )
    .await
    .map(|_| ())
}

/// Claude Code の実行ファイルを差し替える環境変数（claude-agent-acp が読む）。
const CLAUDE_EXECUTABLE_ENV: &str = "CLAUDE_CODE_EXECUTABLE";

/// [`CLAUDE_EXECUTABLE_ENV`] の指定を使わなかったことを、会話へ知らせたか（アプリの起動ごとに 1 回）。
/// 指定を直すまでどのスレッドでも同じことが起きるので、起こすたびに会話へ積まない（ログには毎回出す）。
static MISSING_CLAUDE_EXECUTABLE_NOTICED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// `CLAUDE_CODE_EXECUTABLE` が**無いファイル**を指していたら、その指定を使わない（指していた先を返す）。
///
/// アダプタはこの変数の値をそのまま Claude Code の実行ファイルとして起こす。無いファイルを指すと
/// 「Claude Code native binary not found」で `session/new` も `session/load` も通らず、Claude の
/// スレッドが 1 つも開けなくなる（2026-11-19 実機: launchd の環境に置いた `~/.local/bin/claude` を、
/// npm で入れた側の `claude update` が消した）。空の値は、アダプタも SDK も「指定なし」と読み、
/// アダプタに同梱の Claude Code で起きる（claude-agent-acp 0.73.0 / 0.108.1 のソースで確認）。
///
/// 見るのは子へ渡る値: `spec.env` が先、無ければこのプロセスの環境（launchd・シェルから継いだ物）。
/// リモートは触らない（向こうの環境は起こすまで見えない）。試験はこのプロセスの環境を見ない
/// （開発機の設定で結果を変えない）。
fn ignore_missing_claude_executable(
    host: &dyn Host,
    command: &AgentCommand,
    spec: &mut CommandSpec,
) -> Option<PathBuf> {
    if host.is_remote() || !command.is_claude_adapter() {
        return None;
    }
    let inherited = (!cfg!(test))
        .then(|| std::env::var(CLAUDE_EXECUTABLE_ENV).ok())
        .flatten();
    let missing = missing_claude_executable(
        spec.env.get(CLAUDE_EXECUTABLE_ENV).map(String::as_str),
        inherited.as_deref(),
        // 「無い」と分かった時だけ無い扱い（権限などで読めないだけなら、指定をそのまま渡す）。
        |path| match std::fs::metadata(path) {
            Ok(_) => true,
            Err(error) => !matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ),
        },
    )?;
    spec.env
        .insert(CLAUDE_EXECUTABLE_ENV.to_string(), String::new());
    Some(missing)
}

/// [`ignore_missing_claude_executable`] の判断。`configured` は `spec.env` の値、`inherited` は
/// このプロセスの環境の値。`spec.env` に在れば（空でも）それが子へ渡る値で、空は「指定なし」。
/// 絶対パスだけを確かめる（名前だけの指定は子の PATH で探されるので、ここでは決めない）。
fn missing_claude_executable(
    configured: Option<&str>,
    inherited: Option<&str>,
    exists: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let value = configured.or(inherited).filter(|value| !value.is_empty())?;
    let path = Path::new(value);
    (path.is_absolute() && !exists(path)).then(|| path.to_path_buf())
}

/// Claude をスレッドのモデルで**起こす**ための env（`ANTHROPIC_MODEL`）。
///
/// 渡さないと Claude Code は `~/.claude/settings.json` の `model`（例 `fable[1m]`）で起き、
/// `session/load` ではアダプタがそのモデルへ切り替え、続けて necoder が希望のモデルへ戻す。
/// この往復が会話に `/model fable` → `/model opus` と記録され、エージェントを起こし直すたび
/// （アイドル停止の後の送信など）に会話へ積もる。モデルはそれを「ユーザーが切り替えた」と読んで
/// いた（2026-11-09）。起動時に渡せば最初から希望のモデルで起き、切り替えは起きない。
///
/// 接続（別の宛先）を渡すセッションでは触らない（モデル名の体系が宛先ごとに違う）。
fn launch_model_env(
    command: &AgentCommand,
    preferences: &SessionPreferences,
) -> BTreeMap<String, String> {
    let model = preferences
        .model
        .as_deref()
        .map(str::trim)
        .filter(|model| {
            !model.is_empty()
                && !model.contains(char::is_whitespace)
                && !model.eq_ignore_ascii_case("default")
        })
        .filter(|_| preferences.connection.is_none() && command.is_claude_adapter());
    model
        .map(|model| ("ANTHROPIC_MODEL".to_string(), model.to_lowercase()))
        .into_iter()
        .collect()
}

/// Codex も会話を読む**前**からスレッドのモデルで起こす。load 後の SetConfig だけでは、
/// ローカルの既定モデルで再開したという警告が会話に残る。アダプタが new/load の両方へ渡す
/// CODEX_CONFIG にモデルを足す。Chat・席の権限/MCP 制限を消さないよう、環境変数を重ねた後に
/// オブジェクトを編集する。不正な設定は捨てずにエラーとし、値自体はエラーへ含めない。
fn apply_codex_launch_model(
    command: &AgentCommand,
    preferences: &SessionPreferences,
    spec: &mut CommandSpec,
) -> Result<()> {
    if !command.is_codex_adapter() || preferences.connection.is_some() {
        return Ok(());
    }
    let Some(model) = preferences.model.as_deref().map(str::trim).filter(|model| {
        !model.is_empty()
            && !model.contains(char::is_whitespace)
            && !model.eq_ignore_ascii_case("default")
    }) else {
        return Ok(());
    };
    let mut config = match spec.env.get("CODEX_CONFIG") {
        Some(config) => serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(config)
            .map_err(|_| {
                anyhow::anyhow!("Codex の CODEX_CONFIG は JSON オブジェクトで指定してください")
            })?,
        None => serde_json::Map::new(),
    };
    config.insert("model".into(), model.into());
    spec.env
        .insert("CODEX_CONFIG".into(), serde_json::to_string(&config)?);
    Ok(())
}

/// 1 回の起動に持ち込むもの（[`Attempt::Restart`] の続き）。
struct AttemptStart {
    /// セッションを開いたら最初に流す指示（送り直す指示と、前の起動のターン中に届いた設定の変更）。
    pending: std::collections::VecDeque<SessionCommand>,
    /// コネクタが使えずに起こし直した回数（最初の起動は 0）。
    restarts: usize,
}

/// [`run_session_on`] の 1 回の起動（プロセスを起こして、セッションが終わるまで）。
#[allow(clippy::too_many_arguments)]
async fn run_session_attempt(
    host: &Arc<dyn Host>,
    command: &AgentCommand,
    task_env: &std::collections::HashMap<String, String>,
    preferences: &SessionPreferences,
    route: ConnectionRoute,
    start: AttemptStart,
    command_rx: &mut mpsc::UnboundedReceiver<SessionCommand>,
    event_tx: &mpsc::UnboundedSender<AgentEvent>,
) -> Result<Attempt> {
    let connection_env = preferences
        .connection
        .as_ref()
        .filter(|_| route == ConnectionRoute::Env)
        .map(|connection| connection.env.clone())
        .unwrap_or_default();
    let mut spec = CommandSpec::new(command.path.to_string_lossy(), &command.cwd)
        .args(command.args.clone())
        // いちばん弱い層（task.env・agent_servers・プリセット・接続のどれでも上書きできる）。
        .envs(launch_model_env(command, preferences))
        .envs(task_env.clone())
        .envs(command.env.clone())
        // プリセットの環境変数が後＝ユーザーの agent_servers 設定より優先（Chat の持ち込み遮断は設定で外せない）。
        .envs(preferences.preset.env.clone())
        // 接続の変数が最後（task.env・agent_servers・プリセットのどれにも上書きさせない）。
        .envs(connection_env);
    apply_codex_launch_model(command, preferences, &mut spec)?;
    // 起動してすぐ落ちた時の stderr から伏せる値（env に加え、`providers/set` のヘッダ＝キー）。
    let mut secret_env = spec.env.clone();
    if let Some(provider) = preferences
        .connection
        .as_ref()
        .and_then(|connection| connection.provider.as_ref())
    {
        for (name, value) in &provider.headers {
            secret_env.insert(format!("CONNECTION_HEADER_{name}"), value.clone());
        }
    }
    // 無いファイルを指す `CLAUDE_CODE_EXECUTABLE` は使わない（アダプタに同梱の Claude Code で起こす）。
    if let Some(missing) = ignore_missing_claude_executable(host.as_ref(), command, &mut spec) {
        let message = format!(
            "{CLAUDE_EXECUTABLE_ENV} が指す {} が見つかりません。この指定は使わず、アダプタに同梱の Claude Code で起動します。",
            missing.display()
        );
        eprintln!("{message}");
        if !MISSING_CLAUDE_EXECUTABLE_NOTICED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            event_tx.unbounded_send(AgentEvent::Notice(message)).ok();
        }
    }
    // MCP の stdio サーバはエージェントと同じホストで起動される＝リモートでは接続元のコマンドを
    // 渡しても意味がない。判定はここで取る。
    let is_remote = host.is_remote();
    let spawned_at = std::time::Instant::now();
    let watch_connectors = preferences.preset.watch_connectors;
    let AttemptStart {
        pending: mut carried,
        restarts,
    } = start;
    let mut process = host
        .spawn_process(&spec)
        .with_context(|| format!("ACP agent を起動できない: {}", command.path.display()))?;
    let stdin = process.take_stdin()?;
    let stdout = process.take_stdout()?;
    let transport = acp::ByteStreams::new(
        blocking::Unblock::new(stdin),
        blocking::Unblock::new(stdout),
    );
    // ログイン中に URL を読む（[`run_login`]）。
    let login_stderr = process.stderr_tail();

    let cwd = command.cwd.clone();
    // セッションを開けたか（開く前の失敗だけを「起動してすぐ終わった」として理由を見せる）。
    let session_opened = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let opened = session_opened.clone();
    let exit_events = event_tx.clone();
    // `providers/set` を断られた（セッションは開いていない・UI が言葉にする）。
    let mut provider_rejected: Option<connections::ProviderRejected> = None;
    let outcome = acp::Client
        .builder()
        .connect_with(transport, async |connection| {
            let initialized = with_handshake_timeout(
                "ACP initialize",
                connection.send_request(initialize_request()).block_task(),
            )
            .await?;
            // ACP でログインできる方式。空か、待つ相手がいなければ `auth_required` は普通の失敗。
            let login_choices = if preferences.login_prompt {
                auth_choices(&initialized.auth_methods)
            } else {
                Vec::new()
            };
            // ログイン待ちの間に届いた設定の変更（ターンの待ち行列へ引き継ぐ）。
            let mut deferred: std::collections::VecDeque<SessionCommand> =
                std::mem::take(&mut carried);
            // この起動で最初の指示か（コネクタの一覧が揃うのを待つのは最初の 1 回だけ）。
            let mut first_prompt = true;
            // このセッションを開くまでにログインしたか（開いてから UI に知らせる）。
            let mut logged_in = false;
            // 接続（issue #38 H3）: `providers/set` を `session/new` / `session/load` より前に送る。
            // 広告しないエージェントにはセッションを開かずに戻り、env で起こし直してもらう。
            if route == ConnectionRoute::Providers {
                if initialized.agent_capabilities.providers.is_none() {
                    return Ok(Attempt::NeedsEnv);
                }
                if let Some((name, provider)) = preferences.connection.as_ref().and_then(|launch| {
                    launch
                        .provider
                        .as_ref()
                        .map(|provider| (launch.name.as_str(), provider))
                }) {
                    if let Err(error) = set_provider(&connection, provider).await {
                        provider_rejected = Some(connections::ProviderRejected {
                            connection: name.to_string(),
                            reason: error.to_string(),
                        });
                        return Err(error);
                    }
                }
            }
            // 前回のセッション id があり、エージェントが `loadSession` を広告していれば `session/load`
            // で会話を引き継ぐ（SSH 切断・再起動のあとも同じスレッドで続きが話せる）。
            //
            // load 中にエージェントは履歴を `session/update` で**再生**してから応答する。crate は
            // ハンドラ未登録のセッション宛て通知を捨てずに**溜めて attach 時に流す**ので、先に
            // 仮の応答で attach し、load を待つ間に届く update を自分のチャネルで受けて捨てる
            // ＝ transcript に古い会話が二重に載らない。応答と同時に ready だった分も捨て切る。
            // ただし**状態**（コマンド一覧・会話名・目標）は捨てずに流す（[`forward_replayed_state`]）。
            // 再生と同じ窓で届くことがあり、捨てると次の更新まで `/` 補完が空になる。
            // エージェント側の過去の会話を開いた時（`replay_history`）だけは、再生を transcript の
            // 項目へ畳んで load の成功後に 1 回で渡す（O15・[`history::ReplayLog`]）。
            // load が失敗したら（id が古い・エージェント側の記録が消えた）新規セッションで続ける。
            // ただし transport が閉じていたら続けても無駄なのでそのまま抜ける。
            // このセッションで使える MCP サーバを ACP の型へ写す。**渡さない限りエージェントからは
            // 1 つも見えない**（`mcp` モジュール冒頭）。渡せなかったものは黙って落とさず知らせる。
            let (mcp_servers, skipped_mcp) = mcp::to_acp_servers(
                &preferences.mcp_servers,
                &initialized.agent_capabilities.mcp_capabilities,
                is_remote,
            );
            for (name, reason) in &skipped_mcp {
                let message = format!(
                    "MCP サーバ「{name}」を渡せませんでした: {}",
                    reason.describe()
                );
                eprintln!("{message}");
                event_tx.unbounded_send(AgentEvent::Notice(message)).ok();
            }

            // プリセットの `_meta`。new と load で同じ物を使う（上の `preset` のコメント参照）。
            let mut session_meta = preferences.preset.to_meta();
            // Claude には、ターンの外で続いている仕事の知らせも頼む（[`background`]）。
            if command.is_claude_adapter() {
                session_meta = Some(background::watch(session_meta));
            }

            let accepts_images = initialized.agent_capabilities.prompt_capabilities.image;
            let can_load = initialized.agent_capabilities.load_session;
            let mut resumed_session = None;
            let fork_source = preferences.fork.clone();
            if let Some(source) = fork_source.as_ref() {
                if initialized
                    .agent_capabilities
                    .session_capabilities
                    .fork
                    .is_none()
                {
                    eprintln!("ACP session/fork を広告していない（新規セッションで続行）");
                } else {
                    let mut may_retry_fork = !login_choices.is_empty();
                    loop {
                        let forked = connection
                            .send_request(
                                v1::ForkSessionRequest::new(source.clone(), &cwd)
                                    .mcp_servers(mcp_servers.clone())
                                    .meta(session_meta.clone()),
                            )
                            .block_task()
                            .await;
                        match forked {
                            Ok(forked) => {
                                let session = connection.attach_session(
                                    v1::NewSessionResponse::new(forked.session_id)
                                        .modes(forked.modes.clone())
                                        .config_options(forked.config_options.clone())
                                        .meta(forked.meta),
                                    Vec::new(),
                                )?;
                                resumed_session =
                                    Some((session, forked.modes, forked.config_options));
                            }
                            Err(error) if acp::is_incoming_transport_closed(&error) => {
                                return Err(error)
                            }
                            Err(error) if may_retry_fork && is_auth_required(&error) => {
                                may_retry_fork = false;
                                if !wait_for_login(
                                    &connection,
                                    None,
                                    &login_stderr,
                                    &login_choices,
                                    &mut *command_rx,
                                    &mut deferred,
                                    event_tx,
                                )
                                .await?
                                {
                                    return Ok(Attempt::Finished);
                                }
                                logged_in = true;
                                continue;
                            }
                            Err(error) => {
                                eprintln!(
                                    "ACP session/fork に失敗（新規セッションで続行）: {error}"
                                );
                            }
                        }
                        break;
                    }
                }
            }
            let resume_id = preferences
                .resume
                .clone()
                .filter(|_| can_load && fork_source.is_none());
            if let Some(previous) = resume_id {
                use futures::future::FutureExt as _;
                // 未ログインで load を断られた時は、ログインしてから 1 回だけ読み直す（会話を失わない）。
                let mut may_retry_load = !login_choices.is_empty();
                loop {
                    let mut replay_log = preferences
                        .replay_history
                        .then(|| history::ReplayLog::new(history::REPLAY_KEEP));
                    let mut session = connection.attach_session(
                        v1::NewSessionResponse::new(previous.clone()),
                        Vec::new(),
                    )?;
                    let load = connection
                        .send_request(
                            v1::LoadSessionRequest::new(previous.clone(), &cwd)
                                .mcp_servers(mcp_servers.clone())
                                .meta(session_meta.clone()),
                        )
                        .block_task()
                        .fuse();
                    futures::pin_mut!(load);
                    let loaded = loop {
                        let update = session.read_update().fuse();
                        futures::pin_mut!(update);
                        futures::select_biased! {
                            update = update => match update {
                                // 履歴の再生。状態は流し、本文は畳む（replay_history の時）か捨てる。
                                Ok(replayed) => {
                                    forward_replayed_state(replayed, &event_tx, replay_log.as_mut())
                                        .await;
                                    continue;
                                }
                                Err(error) => break Err(error),
                            },
                            result = load => break result,
                        }
                    };
                    while let Some(Ok(replayed)) = session.read_update().now_or_never() {
                        forward_replayed_state(replayed, &event_tx, replay_log.as_mut()).await;
                    }
                    match loaded {
                        Ok(loaded) => {
                            if let Some(replay_log) = replay_log.take() {
                                let (items, omitted) = replay_log.finish();
                                event_tx
                                    .unbounded_send(AgentEvent::HistoryReplayed { items, omitted })
                                    .ok();
                            }
                            resumed_session = Some((session, loaded.modes, loaded.config_options));
                        }
                        Err(error) if acp::is_incoming_transport_closed(&error) => {
                            return Err(error)
                        }
                        Err(error) if may_retry_load && is_auth_required(&error) => {
                            may_retry_load = false;
                            drop(session); // 仮のハンドラを外してからログインへ
                            if !wait_for_login(
                                &connection,
                                None,
                                &login_stderr,
                                &login_choices,
                                &mut *command_rx,
                                &mut deferred,
                                &event_tx,
                            )
                            .await?
                            {
                                return Ok(Attempt::Finished);
                            }
                            logged_in = true;
                            continue;
                        }
                        Err(error) => {
                            eprintln!("ACP session/load に失敗（新規セッションで続行）: {error}");
                            drop(session); // 仮のハンドラを外してから session/new へ
                        }
                    }
                    break;
                }
            }
            let resumed = resumed_session.is_some();
            let (mut session, modes_state, config_options) = match resumed_session {
                Some(resumed_session) => resumed_session,
                None => {
                    // セッションを手動生成する（`start_session` は応答の `config_options` を捨てるため）。
                    // NewSessionResponse から config_options を取り出してから attach する。
                    let response = loop {
                        let attempt = connection
                            .send_request(
                                v1::NewSessionRequest::new(&cwd)
                                    .mcp_servers(mcp_servers.clone())
                                    .meta(session_meta.clone()),
                            )
                            .block_task()
                            .await;
                        match attempt {
                            Ok(response) => break response,
                            Err(error) if !login_choices.is_empty() && is_auth_required(&error) => {
                                // ログインが通ったのに断られたら、その理由をカードに出す
                                // （例: 方式は選べたが GEMINI_API_KEY が無い）。
                                let detail = logged_in.then(|| auth_failure_text(&error));
                                if !wait_for_login(
                                    &connection,
                                    detail,
                                    &login_stderr,
                                    &login_choices,
                                    &mut *command_rx,
                                    &mut deferred,
                                    &event_tx,
                                )
                                .await?
                                {
                                    return Ok(Attempt::Finished);
                                }
                                logged_in = true;
                            }
                            Err(error) => return Err(error),
                        }
                    };
                    let modes_state = response.modes.clone();
                    let config_options = response.config_options.clone();
                    let session = connection.attach_session(response, Vec::new())?;
                    (session, modes_state, config_options)
                }
            };
            opened.store(true, std::sync::atomic::Ordering::SeqCst);
            if logged_in {
                event_tx.unbounded_send(AgentEvent::AuthLoginCompleted).ok();
            }
            // 実行中のターンへの差し込み（`_session/steering`）を受けるか。initialize の実物で決める。
            let steerable = steering_supported(initialized.meta.as_ref());
            event_tx
                .unbounded_send(AgentEvent::SessionStarted {
                    session_id: session.session_id().to_string(),
                    resumed,
                    resumable: can_load,
                    steerable,
                })
                .ok();
            // 目標への操作の入口（Codex の `_meta.goal`・O17）。広告した時だけ流す（UI は
            // SessionStarted で前の操作を消すので、広告が無ければ操作は出ない）。
            let goal_control = goal_controls(initialized.meta.as_ref());
            if let Some((_, actions)) = goal_control.as_ref() {
                event_tx
                    .unbounded_send(AgentEvent::GoalControls(actions.clone()))
                    .ok();
            }
            // 目標への操作を送る（応答は待たない・結果は `_meta.goal` の更新で届く）。
            let session_id_text = session.session_id().to_string();
            let send_goal_action = |action: GoalAction| {
                let Some((method, _)) = goal_control.as_ref() else {
                    return;
                };
                let params = serde_json::json!({
                    "sessionId": session_id_text,
                    "action": action.as_str(),
                });
                match acp::UntypedMessage::new(method, params) {
                    Ok(message) => connection.send_request(message).detach(),
                    Err(error) => eprintln!("目標の操作を組めない: {error}"),
                }
            };
            // 差し込みを送り、応答の future を返す（応答はターン・待機中の select で待つ）。
            let send_steer = |text: String, images: Vec<PromptImage>| {
                use futures::future::FutureExt as _;
                let params = SteerParams {
                    session_id: session_id_text.clone(),
                    prompt: prompt_blocks(text, images, accepts_images, &event_tx),
                    meta: serde_json::json!({"steering": {"idleBehavior": "promptRequired"}}),
                };
                match acp::UntypedMessage::new(STEER_METHOD, params) {
                    Ok(message) => connection.send_request(message).block_task().boxed(),
                    Err(error) => futures::future::ready(Err(error)).boxed(),
                }
                .fuse()
            };

            // エージェントが広告する権限モード一覧 + 現在モードを UI へ（セレクタを実モードで組む）。
            // 希望モードが広告に在れば**ここで**（初回 prompt より前に）set_mode し、UI へは
            // 適用後の current を流す＝UI 側の照合が一致して二重送信にならない。
            let advertised = modes_state.as_ref().map(|state| {
                let modes: Vec<(String, String)> = state
                    .available_modes
                    .iter()
                    .map(|mode| (mode.id.to_string(), mode.name.clone()))
                    .collect();
                (modes, state.current_mode_id.to_string())
            });
            if let Some((modes, mut current)) = advertised {
                let desired_id = preferences.mode.as_deref().and_then(|desired| {
                    modes
                        .iter()
                        .find(|(id, _)| id == desired)
                        .map(|(id, _)| id.clone())
                });
                if let Some(desired_id) = desired_id {
                    if desired_id != current
                        && connection
                            .send_request(v1::SetSessionModeRequest::new(
                                session.session_id().clone(),
                                desired_id.clone(),
                            ))
                            .block_task()
                            .await
                            .is_ok()
                    {
                        current = desired_id;
                    }
                }
                event_tx
                    .unbounded_send(AgentEvent::Modes { modes, current })
                    .ok();
            }
            // 設定オプション（モデル・思考レベル）も**初回 prompt より前に**スレッドの希望へ合わせる。
            // UI は `Configs` を受けてから `SetConfig` を送るが、遅延起動ではそれが Prompt の後ろに
            // 並び、ターン中は deferred に積まれる＝初回ターンがエージェント既定モデルで走る
            // （ピルは Opus・応答は Fable、の正体。モードの bypass レースと同じ構造）。
            // 広告に無い希望は送らない（UI が広告 current を採用してピルを合わせる）。
            // 適用後の一覧を UI へ流せば、UI 側の照合が一致して二重送信にならない。
            if let Some(options) = &config_options {
                let mut configs = map_config_options(options);
                // モデル → 思考量 → その他の順。モデルを変えると思考量の段と Fast mode の有無が
                // 変わるので、1 つ送るたびに応答の一覧で引き直す。
                let wishes = [
                    (preferences.model.as_deref())
                        .map(|desired| ConfigWish::Category(ConfigCategory::Model, desired)),
                    (preferences.effort.as_deref())
                        .map(|desired| ConfigWish::Category(ConfigCategory::ThoughtLevel, desired)),
                ]
                .into_iter()
                .flatten()
                .chain(
                    preferences
                        .options
                        .iter()
                        .map(|(config_id, stored)| ConfigWish::Stored(config_id, stored)),
                );
                for wish in wishes {
                    let preferred = match wish {
                        ConfigWish::Category(category, desired) => {
                            find_config_choice(&configs, category, desired)
                        }
                        ConfigWish::Stored(config_id, stored) => {
                            find_stored_config(&configs, config_id, stored)
                        }
                    };
                    let Some(preferred) = preferred.filter(|preferred| !preferred.is_current)
                    else {
                        continue;
                    };
                    if let Ok(response) = connection
                        .send_request(v1::SetSessionConfigOptionRequest::new(
                            session.session_id().clone(),
                            preferred.config_id,
                            preferred.value.to_acp(),
                        ))
                        .block_task()
                        .await
                    {
                        configs = map_config_options(&response.config_options);
                    }
                }
                event_tx.unbounded_send(AgentEvent::Configs(configs)).ok();
            }

            // ターン中に `session/cancel` を送るための ID（`session` はターン中
            // `read_update` で可変借用されるので、先に控えておく）。
            let session_id = session.session_id().clone();
            // `deferred`: ターン中に届いた非 Cancel コマンド（モデル変更等）を落とさないための待ち行列。
            // ターンが畳まれてから順に処理する（ログイン待ちの間に届いた分から続く）。
            // 応答を待っている差し込み（ターンを跨いで見張る）。
            let mut steering = Steering::new();
            // ターンの外で続いている仕事。プロセスごとに空から数える（前のプロセスの物は残っていない）。
            let mut background = background::BackgroundWork::default();

            // UI からの指示（prompt / モード変更）を単一チャネルで捌く。
            loop {
                let session_command = match deferred.pop_front() {
                    Some(command) => command,
                    None => {
                        // 待機中も transport の EOF を見張る。command だけを待つと、SSH 切断で
                        // エージェントが消えても次の送信まで気付けず、送信して初めて
                        // 「Incoming transport closed」になる（2026-09-08 の報告の片割れ）。
                        //
                        // エージェントからの更新も待機中に読む（ターン中と同じ道を通す）。コマンド
                        // 一覧は `session/new` の直後、会話名はターン終了の数秒後に届くのが普通で、
                        // 読まずにいると次の prompt の頭まで UI に届かない（O2）。更新を先に読むのは
                        // ターン中と同じ理由（送った prompt より前に届いた更新を後回しにしない）。
                        use futures::future::FutureExt as _;
                        let idle_event = {
                            let update = session.read_update().fuse();
                            let next_command = command_rx.next().fuse();
                            let closed = connection.incoming_closed().fuse();
                            futures::pin_mut!(update, next_command, closed);
                            futures::select_biased! {
                                update = update => IdleEvent::Update(update),
                                response = &mut steering.response => IdleEvent::Steered(response),
                                command = next_command => IdleEvent::Command(command),
                                _ = closed => IdleEvent::Closed,
                            }
                        };
                        match idle_event {
                            IdleEvent::Update(Ok(message)) => {
                                handle_session_message(message, &event_tx, &mut background).await?;
                                continue;
                            }
                            // ターンの閉じ際に送った差し込みの応答。待っている分があっても、もう
                            // ターンが無いので送らずに返す。
                            IdleEvent::Steered(response) => {
                                if response
                                    .as_ref()
                                    .is_err_and(acp::is_incoming_transport_closed)
                                {
                                    event_tx.unbounded_send(AgentEvent::SessionLost).ok();
                                    break;
                                }
                                steering.settle(response, &event_tx);
                                steering.release_waiting(&event_tx);
                                continue;
                            }
                            IdleEvent::Update(Err(error)) => {
                                if acp::is_incoming_transport_closed(&error) {
                                    event_tx.unbounded_send(AgentEvent::SessionLost).ok();
                                    break;
                                }
                                // 更新のチャネルが壊れた（セッションが持つ限り起きない）。読み直しても
                                // 同じ失敗が即返るだけなので、空回りさせずにセッションを畳む。
                                return Err(error);
                            }
                            IdleEvent::Command(Some(command)) => command,
                            // UI が送信ハンドルを drop した＝このセッションは終わり。
                            IdleEvent::Command(None) => break,
                            IdleEvent::Closed => {
                                // 閉じる直前に届いていた更新（会話名など）は取りこぼさず流してから畳む。
                                while let Some(Ok(message)) = session.read_update().now_or_never() {
                                    if let Err(error) =
                                        handle_session_message(message, &event_tx, &mut background)
                                            .await
                                    {
                                        eprintln!("切断直前の更新を処理できない: {error}");
                                    }
                                }
                                event_tx.unbounded_send(AgentEvent::SessionLost).ok();
                                break;
                            }
                        }
                    }
                };
                let (prompt, images) = match session_command {
                    SessionCommand::Prompt(prompt) => (prompt, Vec::new()),
                    SessionCommand::PromptWithImages { text, images } => (text, images),
                    // ターン外の cancel は畳む対象が無いので黙って捨てる。
                    SessionCommand::Cancel => continue,
                    // 開いたセッションでトークンが切れた時のログイン。通ったら UI が最後の発話を送り直す。
                    SessionCommand::Authenticate(method_id) => {
                        match run_login(
                            &connection,
                            method_id,
                            &login_stderr,
                            &login_choices,
                            &mut *command_rx,
                            &mut deferred,
                            &event_tx,
                        )
                        .await?
                        {
                            LoginOutcome::Completed => {
                                event_tx.unbounded_send(AgentEvent::AuthLoginCompleted).ok();
                            }
                            LoginOutcome::Failed(reason) => {
                                event_tx
                                    .unbounded_send(AgentEvent::AuthRequired {
                                        choices: login_choices.clone(),
                                        detail: Some(reason),
                                    })
                                    .ok();
                            }
                            LoginOutcome::Abandoned => break,
                        }
                        continue;
                    }
                    // 差し込む先のターンが無い。送らずに返す（UI が普通の送信として送り直す）。
                    SessionCommand::Steer { id, .. } => {
                        event_tx
                            .unbounded_send(AgentEvent::Steered {
                                id,
                                outcome: SteerOutcome::TurnOver,
                            })
                            .ok();
                        continue;
                    }
                    SessionCommand::Goal(action) => {
                        send_goal_action(action);
                        continue;
                    }
                    SessionCommand::SetMode(mode_id) => {
                        connection
                            .send_request(v1::SetSessionModeRequest::new(
                                session.session_id().clone(),
                                mode_id,
                            ))
                            .block_task()
                            .await
                            .ok();
                        continue;
                    }
                    SessionCommand::SetConfig { config_id, value } => {
                        // モデル/思考レベル/Fast mode 等を変更。応答は更新後の一覧なので UI へ反映する。
                        if let Ok(response) = connection
                            .send_request(v1::SetSessionConfigOptionRequest::new(
                                session.session_id().clone(),
                                config_id,
                                value.to_acp(),
                            ))
                            .block_task()
                            .await
                        {
                            event_tx
                                .unbounded_send(AgentEvent::Configs(map_config_options(
                                    &response.config_options,
                                )))
                                .ok();
                        }
                        continue;
                    }
                };
                // `Session::send_prompt` は使わない: あれは応答ハンドラを接続内タスクとして spawn
                // するため、エージェントがエラー応答を返す（例: API のストリーミング切断）と
                // タスクアクター経由で接続ドライバごと落ち、「ACP セッションが異常終了」になる。
                // 自前送信して応答をターンループで待てば、失敗を**そのターンだけ**に留められる
                // （応答が返せている＝接続もプロセスも生きているので、セッションを維持して再送できる）。
                // コネクタを見張るセッションは、起こしてすぐの指示を一覧が揃うまで待たせる
                // （[`connector_grace`]）。先張り・入力中に起こしたなら、たいてい待ちは残っていない。
                if watch_connectors && std::mem::take(&mut first_prompt) {
                    let grace = connector_grace(restarts);
                    let waited = spawned_at.elapsed();
                    if waited < grace {
                        let rest = grace - waited;
                        blocking::unblock(move || std::thread::sleep(rest)).await;
                    }
                }
                // 起こし直す時に同じ指示を送り直せるよう、送る前に控えておく。
                let resend = watch_connectors.then(|| {
                    if images.is_empty() {
                        SessionCommand::Prompt(prompt.clone())
                    } else {
                        SessionCommand::PromptWithImages {
                            text: prompt.clone(),
                            images: images.clone(),
                        }
                    }
                });
                // 起こし直すと決めたターン。以後の更新は UI へ流さず（捨てる先へ流す）、終端で
                // [`Attempt::Restart`] を返す。権限の問いは受け手が居ないので取り消し扱いになる。
                let mut restarting = false;
                let (discard_tx, _discarded) = mpsc::unbounded::<AgentEvent>();
                let prompt_response = connection
                    .send_request(v1::PromptRequest::new(
                        session_id.clone(),
                        prompt_blocks(prompt, images, accepts_images, &event_tx),
                    ))
                    .block_task()
                    .fuse();
                futures::pin_mut!(prompt_response);
                // ここからが本当のターン開始。deferred から走った 2 本目も含め、UI に
                // running を立てさせる（楽観 UI の取りこぼしを塞ぐ）。TurnEnded と対になる。
                event_tx.unbounded_send(AgentEvent::TurnStarted).ok();
                loop {
                    // エージェントの更新・差し込みの応答・prompt 応答・UI のコマンドを**同時に**
                    // 待つ。こうしないとターン中（`read_update` で待っている間）に cancel を受け取れない。
                    // `read_update` はチャネル受信なので途中で future を捨てても取りこぼさない。
                    // `select_biased!` の順（ARCHITECTURE §7.6）:
                    // - 更新が最初: 応答（終端）が届いた時点で未処理の update がチャネルに残って
                    //   いることがあり（応答は stream 上最後だが、両者が同時に ready になる）、
                    //   公平 select だと末尾のチャンクを取りこぼす。
                    // - 差し込みの応答を prompt 応答より先に: 同時に届いたら、差し込んだ文を
                    //   ターンの終わりより前に置く（UI はそこで transcript に入れる）。
                    // - prompt 応答をコマンドより先に: 終端が手元に届いているのに、`Steer` を
                    //   終わったターンへ送らない（codex-acp はそれを自分のターンにしてしまう）。
                    let turn_event = {
                        use futures::future::FutureExt as _;
                        let update = session.read_update().fuse();
                        let command = command_rx.next().fuse();
                        futures::pin_mut!(update, command);
                        futures::select_biased! {
                            update = update => TurnEvent::Update(update),
                            response = &mut steering.response => TurnEvent::Steered(response),
                            result = prompt_response => TurnEvent::PromptFinished(result),
                            command = command => TurnEvent::Command(command),
                        }
                    };
                    let update = match turn_event {
                        TurnEvent::Command(Some(SessionCommand::Cancel)) => {
                            // 人が止めた。起こし直しの途中でも、送り直さずに普通に畳む。
                            restarting = false;
                            // 通知なので応答は無い。エージェントが `StopReason::Cancelled` を
                            // 返してターンを畳む → 下の StopReason 分岐で TurnEnded が流れる。
                            connection
                                .send_notification(v1::CancelNotification::new(session_id.clone()))
                                .ok();
                            continue;
                        }
                        // 目標の操作は待たずに送る（目標が自走させているターンを止めたい時こそ使う）。
                        TurnEvent::Command(Some(SessionCommand::Goal(action))) => {
                            send_goal_action(action);
                            continue;
                        }
                        // 実行中のターンへの差し込み。後回し（deferred）にしない — 待つとターンが
                        // 閉じてから届き、差し込む意味が無くなる。広告の無いエージェントには送らない。
                        TurnEvent::Command(Some(SessionCommand::Steer { id, text, images })) => {
                            if !steerable {
                                event_tx
                                    .unbounded_send(AgentEvent::Steered {
                                        id,
                                        outcome: SteerOutcome::Refused(
                                            "このエージェントは差し込みを広告していない"
                                                .to_string(),
                                        ),
                                    })
                                    .ok();
                            } else if steering.in_flight.is_some() {
                                steering.waiting.push_back((id, text, images));
                            } else {
                                steering.in_flight = Some(id);
                                steering.response = send_steer(text, images);
                            }
                            continue;
                        }
                        TurnEvent::Steered(response) => {
                            if response
                                .as_ref()
                                .is_err_and(acp::is_incoming_transport_closed)
                            {
                                event_tx.unbounded_send(AgentEvent::SessionLost).ok();
                                return Ok(Attempt::Finished);
                            }
                            steering.settle(response, &event_tx);
                            // 待っていた次の分を送る（まだターン中）。
                            if let Some((id, text, images)) = steering.waiting.pop_front() {
                                steering.in_flight = Some(id);
                                steering.response = send_steer(text, images);
                            }
                            continue;
                        }
                        // ターン中のモデル変更等は畳んでから処理する（取りこぼさない）。
                        TurnEvent::Command(Some(other)) => {
                            deferred.push_back(other);
                            continue;
                        }
                        // UI が drop した。ターンを畳んで外側も抜ける。
                        TurnEvent::Command(None) => break,
                        TurnEvent::Update(Ok(update)) => update,
                        TurnEvent::Update(Err(error)) => {
                            if acp::is_incoming_transport_closed(&error) {
                                event_tx.unbounded_send(AgentEvent::SessionLost).ok();
                                return Ok(Attempt::Finished);
                            }
                            steering.release_waiting(&event_tx);
                            event_tx
                                .unbounded_send(AgentEvent::Failed(error.to_string()))
                                .ok();
                            break;
                        }
                        // ターンの終端。中断（拒否/キャンセル）は「注意を要する終わり方」として
                        // 区別する。上限到達・未知バリアントは完了扱い（会話は続けられる）。
                        TurnEvent::PromptFinished(Ok(_)) | TurnEvent::PromptFinished(Err(_))
                            if restarting =>
                        {
                            steering.release_waiting(&event_tx);
                            if let Some(resend) = resend {
                                deferred.push_front(resend);
                            }
                            return Ok(Attempt::Restart {
                                session_id: session_id.to_string(),
                                pending: std::mem::take(&mut deferred),
                            });
                        }
                        TurnEvent::PromptFinished(Ok(response)) => {
                            let end = match response.stop_reason {
                                v1::StopReason::Refusal | v1::StopReason::Cancelled => {
                                    TurnEnd::Interrupted
                                }
                                _ => TurnEnd::Completed,
                            };
                            // このターンに使ったトークン（O11）。UI は TurnEnded でコストと一緒に台帳へ書く。
                            if let Some(tokens) = response
                                .meta
                                .as_ref()
                                .and_then(usage::turn_tokens_from_quota)
                            {
                                event_tx.unbounded_send(AgentEvent::TurnUsage(tokens)).ok();
                            }
                            // まだ送っていない差し込みは、閉じたターンには送らない（UI が送り直す）。
                            // 応答を待っている分は待機中に届く。
                            steering.release_waiting(&event_tx);
                            event_tx
                                .unbounded_send(AgentEvent::TurnEnded { reason: end })
                                .ok();
                            break;
                        }
                        // prompt がエラー応答で終わった（例: 「Connection closed mid-response」＝
                        // API のストリーミング切断）。Failed は UI 側で running を落として
                        // transcript にエラーを出す終端イベント。このターンだけ畳み、外側ループへ
                        // 戻ってセッションを維持する（ユーザーは同じスレッドで再送できる）。
                        TurnEvent::PromptFinished(Err(error)) => {
                            if acp::is_incoming_transport_closed(&error) {
                                // エージェントが消えた（プロセス終了・SSH 切断）。このセッションは
                                // 二度と応答しない（crate は EOF 後の request を即座に同じエラーで
                                // 落とす）ので、ターンだけでなくセッションごと畳む。維持すると
                                // 送るたびに「Incoming transport closed」が返り続ける
                                // （2026-09-08 の報告）。UI は SessionLost で送信路を捨て、
                                // 次の送信で立ち上げ直す。
                                event_tx.unbounded_send(AgentEvent::SessionLost).ok();
                                return Ok(Attempt::Finished);
                            }
                            steering.release_waiting(&event_tx);
                            event_tx
                                .unbounded_send(AgentEvent::Failed(error.to_string()))
                                .ok();
                            // 動いていたセッションでログインが切れた。方式を見せて選び直してもらう。
                            if !login_choices.is_empty() && is_auth_required(&error) {
                                event_tx
                                    .unbounded_send(AgentEvent::AuthRequired {
                                        choices: login_choices.clone(),
                                        detail: None,
                                    })
                                    .ok();
                            }
                            break;
                        }
                    };
                    // 通知（本文・ツール・状態）とリクエスト（権限確認・Elicitation）を捌く。リクエストは
                    // 応答するまで返らない＝ターンは正しくブロックされる（agent 側も待っている）。
                    let sink = if restarting { &discard_tx } else { &event_tx };
                    let report = handle_session_message(update, sink, &mut background).await?;
                    let Some(report) = report.filter(|_| watch_connectors && !restarting) else {
                        continue;
                    };
                    if report.any_listed() {
                        remember_connectors(true);
                    }
                    match judge_connectors(&report, connectors_expected(), restarts) {
                        ConnectorVerdict::Fine => {}
                        ConnectorVerdict::Restart => {
                            eprintln!(
                                "claude.ai のコネクタが 1 つも使えない（起こし直し {} 回目）",
                                restarts + 1
                            );
                            restarting = true;
                            connection
                                .send_notification(v1::CancelNotification::new(session_id.clone()))
                                .ok();
                            event_tx
                                .unbounded_send(AgentEvent::ConnectorsReconnecting)
                                .ok();
                        }
                        ConnectorVerdict::GiveUp => {
                            // 起こし直しても空＝本当に無い（外した）のかもしれない。次からは待たない。
                            remember_connectors(false);
                            event_tx
                                .unbounded_send(AgentEvent::ConnectorsUnavailable)
                                .ok();
                        }
                    }
                }
            }
            Ok::<Attempt, acp::Error>(Attempt::Finished)
        })
        .await;
    // 開く前に落ちた（initialize の前後でプロセスが終わった）なら、ACP の「Broken pipe」ではなく
    // 終わり方と stderr の末尾を理由にする（何が悪いかはエージェントしか知らない）。
    if let Some(rejected) = provider_rejected {
        drop(process);
        return Err(anyhow::Error::new(rejected));
    }
    if outcome.is_err() && !session_opened.load(std::sync::atomic::Ordering::SeqCst) {
        if let Some(exited) = startup_exit(&mut process, &secret_env).await {
            drop(process);
            exit_events
                .unbounded_send(AgentEvent::ExitedAtStartup(exited.clone()))
                .ok();
            return Err(anyhow::Error::new(exited));
        }
    }
    let outcome = outcome.context("ACP セッションが異常終了");

    drop(process);
    outcome
}

/// エージェントからの 1 通（`session/update` 通知・権限確認・Elicitation）を捌く。**ターン中と
/// 待機中で同じ道**を通す — 待機中に届いた更新も、ターン中と同じ写像（[`session_update_events`]）で
/// UI へ流れる。リクエストは応答するまで返らない＝呼び出し側のループもそのぶん止まる
/// （エージェント側も待っている）。
///
/// 戻り値はコネクタの一覧（その 1 通がターンの始めの `system/init` だった時だけ）。
async fn handle_session_message(
    message: acp::SessionMessage,
    event_tx: &mpsc::UnboundedSender<AgentEvent>,
    background: &mut background::BackgroundWork,
) -> Result<Option<ConnectorReport>, acp::Error> {
    let acp::SessionMessage::SessionMessage(dispatch) = message else {
        // StopReason は `send_prompt` 経由でしか流れず、ここは自前送信（PromptFinished で終端を
        // 受ける）なので届かない。将来のバリアント（enum は #[non_exhaustive]）ともども無視する。
        return Ok(None);
    };
    let mut connectors = None;
    let background_before = background.clone();
    acp::util::MatchDispatch::new(dispatch)
        .if_notification(async |notification: v1::SessionNotification| {
            if let v1::SessionUpdate::ToolCallUpdate(update) = &notification.update {
                background.apply_tool_result(update.meta.as_ref());
            }
            session_update_events(notification.update, |event| {
                event_tx.unbounded_send(event).ok();
            });
            Ok(())
        })
        .await
        // 頼んだ種類の SDK のメッセージ: 裏の作業と、ターンの始めの `system/init`（コネクタを見張る
        // セッションだけが受け取る）。
        .if_notification(async |notification: ClaudeSdkMessage| {
            background.apply_sdk_message(&notification.message);
            if let Some(report) = connector_report(&notification.message) {
                event_tx
                    .unbounded_send(AgentEvent::Connectors(report.clone()))
                    .ok();
                connectors = Some(report);
            }
            Ok(())
        })
        .await
        // エージェントからの **リクエスト**（権限確認）を捌く。応答するまでこの await は返らない。
        .if_request(
            async |request: v1::RequestPermissionRequest,
                   responder: acp::Responder<v1::RequestPermissionResponse>| {
                handle_permission_request(request, responder, event_tx).await
            },
        )
        .await
        // Elicitation（選択肢付き質問）。権限確認と同じく応答するまで await は返らない。
        .if_request(
            async |request: v1::CreateElicitationRequest,
                   responder: acp::Responder<v1::CreateElicitationResponse>| {
                handle_elicitation_request(request, responder, event_tx).await
            },
        )
        .await
        .otherwise_ignore()?;
    if *background != background_before {
        event_tx
            .unbounded_send(AgentEvent::BackgroundWork(background.clone()))
            .ok();
    }
    Ok(connectors)
}

/// `session/load` が再生する履歴のうち、**状態**（[`is_session_state_event`]）だけを UI へ流す。
/// 本文・ツール呼び出しは transcript に二重に載るので流さない — `replay` があればそこへ畳む
/// （エージェント側の過去の会話を開いた時・O15）。リクエストは再生中には来ない想定で、来ても
/// 従来どおり応答しない（再生を捨てていた頃と同じ扱い）。
async fn forward_replayed_state(
    message: acp::SessionMessage,
    event_tx: &mpsc::UnboundedSender<AgentEvent>,
    replay: Option<&mut history::ReplayLog>,
) {
    let acp::SessionMessage::SessionMessage(dispatch) = message else {
        return;
    };
    let result = acp::util::MatchDispatch::new(dispatch)
        .if_notification(async |notification: v1::SessionNotification| {
            if let Some(replay) = replay {
                replay.push(notification.update.clone());
            }
            session_update_events(notification.update, |event| {
                if is_session_state_event(&event) {
                    event_tx.unbounded_send(event).ok();
                }
            });
            Ok(())
        })
        .await
        .otherwise_ignore();
    if let Err(error) = result {
        eprintln!("session/load の再生中の更新を読めない: {error}");
    }
}

/// 会話の本文ではなくセッションの**状態**を運ぶイベントか（再生中も捨てない物）。
fn is_session_state_event(event: &AgentEvent) -> bool {
    matches!(
        event,
        AgentEvent::Commands(_) | AgentEvent::TitleChanged(_) | AgentEvent::GoalChanged(_)
    )
}

/// ACP の `SessionUpdate` 1 件を UI 向けの [`AgentEvent`] へ簡約して `emit` に渡す（UI に出さない
/// 種類は何も渡さない）。ターン中・待機中・`session/load` の再生で同じ写像を使う。
/// 1 件から 2 つ出ることがある（会話名と目標が同じ `SessionInfoUpdate` に載った時）。
fn session_update_events(update: v1::SessionUpdate, mut emit: impl FnMut(AgentEvent)) {
    match update {
        v1::SessionUpdate::AgentMessageChunk(v1::ContentChunk {
            content: v1::ContentBlock::Text(text),
            ..
        }) => emit(AgentEvent::AgentChunk(text.text)),
        v1::SessionUpdate::AgentThoughtChunk(v1::ContentChunk {
            content: v1::ContentBlock::Text(text),
            ..
        }) => emit(AgentEvent::ThoughtChunk(text.text)),
        v1::SessionUpdate::ToolCall(tool_call) => emit(AgentEvent::ToolStarted(ToolCallInfo {
            id: tool_call.tool_call_id.0.to_string(),
            title: Some(tool_call.title),
            kind: Some(map_tool_kind(tool_call.kind)),
            locations: tool_locations(&tool_call.locations),
            diffs: tool_diffs(&tool_call.content),
            output: tool_output(&tool_call.content),
            completed: tool_completed(tool_call.status),
            parent: subagent_parent(tool_call.meta.as_ref()),
        })),
        v1::SessionUpdate::ToolCallUpdate(update) => {
            let content = update.fields.content.as_deref().unwrap_or(&[]);
            emit(AgentEvent::ToolUpdated(ToolCallInfo {
                id: update.tool_call_id.0.to_string(),
                title: update.fields.title.clone(),
                kind: update.fields.kind.map(map_tool_kind),
                locations: update
                    .fields
                    .locations
                    .as_deref()
                    .map(tool_locations)
                    .unwrap_or_default(),
                diffs: tool_diffs(content),
                output: tool_output(content),
                completed: update.fields.status.and_then(tool_completed),
                parent: subagent_parent(update.meta.as_ref()),
            }));
        }
        v1::SessionUpdate::UsageUpdate(update) => {
            emit(AgentEvent::Usage {
                used: update.used,
                size: update.size,
            });
            // 会話の累計コスト（Claude はターンの結果の分にだけ付く）。負・NaN は捨てる。
            if let Some(cost) = update.cost {
                if cost.amount.is_finite() && cost.amount >= 0.0 {
                    emit(AgentEvent::SessionCost {
                        amount: cost.amount,
                        currency: cost.currency,
                    });
                }
            }
            // Claude のレート制限（`rate_limit_event` の中継）。
            if let Some(limits) = update
                .meta
                .as_ref()
                .and_then(|meta| meta.get("_claude/rateLimit"))
                .and_then(usage::rate_limits_from_claude)
            {
                emit(AgentEvent::RateLimits(limits));
            }
        }
        v1::SessionUpdate::CurrentModeUpdate(update) => {
            emit(AgentEvent::ModeChanged(update.current_mode_id.to_string()))
        }
        v1::SessionUpdate::ConfigOptionUpdate(update) => emit(AgentEvent::Configs(
            map_config_options(&update.config_options),
        )),
        v1::SessionUpdate::Plan(plan) => {
            let items = plan
                .entries
                .iter()
                .map(|entry| PlanItem {
                    content: entry.content.clone(),
                    status: match entry.status {
                        v1::PlanEntryStatus::InProgress => PlanStatus::InProgress,
                        v1::PlanEntryStatus::Completed => PlanStatus::Completed,
                        // Pending + 将来の未知値は未着手扱い（non_exhaustive）。
                        _ => PlanStatus::Pending,
                    },
                })
                .collect();
            emit(AgentEvent::Plan(items));
        }
        // 一覧は毎回全量で届く（差分ではない）＝そのまま置き換えに使える形で渡す。
        v1::SessionUpdate::AvailableCommandsUpdate(update) => emit(AgentEvent::Commands(
            update
                .available_commands
                .into_iter()
                .map(slash_command_from)
                .collect(),
        )),
        v1::SessionUpdate::SessionInfoUpdate(update) => {
            // `title` は「無い（未定義）」と「消した（null）」が別。`_meta` だけの通知（Claude の
            // ファイル変更報告・目標など）で名前を消してはいけないので、未定義は何も出さない。
            match update.title {
                acp::schema::MaybeUndefined::Value(title) => {
                    emit(AgentEvent::TitleChanged(Some(title)))
                }
                acp::schema::MaybeUndefined::Null => emit(AgentEvent::TitleChanged(None)),
                acp::schema::MaybeUndefined::Undefined => {}
            }
            if let Some(goal) = update.meta.as_ref().and_then(|meta| meta.get("goal")) {
                emit(AgentEvent::GoalChanged(goal_from_meta(goal)));
            }
        }
        _ => {}
    }
}

/// ACP の `AvailableCommand` を [`SlashCommand`] へ。入力の種類は今は Unstructured（ヒント文字列）だけ。
fn slash_command_from(command: v1::AvailableCommand) -> SlashCommand {
    let hint = match command.input {
        Some(v1::AvailableCommandInput::Unstructured(input)) => {
            Some(input.hint).filter(|hint| !hint.trim().is_empty())
        }
        _ => None,
    };
    SlashCommand {
        name: command.name,
        description: command.description,
        hint,
    }
}

/// `_meta.goal` の値を [`AgentGoal`] へ。null・目的文の無い物は「目標なし」（`None`）。
/// 形は Claude（`claude-agent-acp` の goal 拡張）と Codex（`codex-acp`）で共通の
/// `{ objective, status, … }`。
fn goal_from_meta(goal: &serde_json::Value) -> Option<AgentGoal> {
    let objective = goal.get("objective")?.as_str()?.trim();
    if objective.is_empty() {
        return None;
    }
    let status = match goal.get("status").and_then(serde_json::Value::as_str) {
        Some("active") | None => GoalStatus::Active,
        Some("paused") => GoalStatus::Paused,
        Some("blocked") => GoalStatus::Blocked,
        Some("complete") => GoalStatus::Complete,
        Some("limited") => GoalStatus::Limited,
        Some(_) => GoalStatus::Other,
    };
    Some(AgentGoal {
        objective: objective.to_string(),
        status,
    })
}

/// `session/request_permission` を UI へ橋渡しして応答する。
/// タイトル・編集差分・選択肢を [`AgentEvent::PermissionRequest`] で流し、UI が選んだ**添字**を
/// `respond` 経由で受け取って `Selected(option_id)` を返す。UI が sender を drop したら `Cancelled`。
/// ACP の `ToolKind` を UI 非依存な [`ToolCallKind`] へ写す（未知値は Other）。
fn map_tool_kind(kind: v1::ToolKind) -> ToolCallKind {
    match kind {
        v1::ToolKind::Read => ToolCallKind::Read,
        v1::ToolKind::Edit => ToolCallKind::Edit,
        v1::ToolKind::Delete => ToolCallKind::Delete,
        v1::ToolKind::Move => ToolCallKind::Move,
        v1::ToolKind::Search => ToolCallKind::Search,
        v1::ToolKind::Execute => ToolCallKind::Execute,
        v1::ToolKind::Think => ToolCallKind::Think,
        v1::ToolKind::Fetch => ToolCallKind::Fetch,
        _ => ToolCallKind::Other,
    }
}

/// ツール内容からファイル編集差分（before/after）を取り出す（権限カードと同じ抽出）。
fn tool_diffs(content: &[v1::ToolCallContent]) -> Vec<PermissionDiff> {
    content
        .iter()
        .filter_map(|item| match item {
            v1::ToolCallContent::Diff(diff) => Some(PermissionDiff {
                path: diff.path.display().to_string(),
                old_text: diff.old_text.clone(),
                new_text: diff.new_text.clone(),
            }),
            _ => None,
        })
        .collect()
}

/// ツール内容から本文テキスト（Bash 出力・Read 概要など）を連結して取り出す。
fn tool_output(content: &[v1::ToolCallContent]) -> Option<String> {
    let mut text = String::new();
    for item in content {
        if let v1::ToolCallContent::Content(block) = item {
            if let v1::ContentBlock::Text(chunk) = &block.content {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&chunk.text);
            }
        }
    }
    (!text.is_empty()).then_some(text)
}

/// prompt を ACP の content ブロック列へ。画像は本文の**前**に置く（「この画像について…」と
/// 続く文が自然に読める順）。受け取れないエージェントには送らず、黙って落とさずに知らせる。
///
/// **slash コマンド（`/compact` 等）は本文 1 ブロックだけで送ること**（画像も添付も付けない。
/// 付けないのは UI 側＝agent_panel の責務）。エージェントごとに「コマンドとして読むブロック」が
/// 違い、複数ブロックでは両立しない: Claude Code は**最後の**ブロック（CLI の入力処理）、
/// `claude-agent-acp` の一部判定と `codex-acp` は**先頭の**ブロックを見る。1 ブロックなら両方に効く。
fn prompt_blocks(
    text: String,
    images: Vec<PromptImage>,
    accepts_images: bool,
    event_tx: &mpsc::UnboundedSender<AgentEvent>,
) -> Vec<v1::ContentBlock> {
    let mut blocks: Vec<v1::ContentBlock> = Vec::new();
    if accepts_images {
        blocks.extend(images.into_iter().map(|image| {
            v1::ContentBlock::Image(v1::ImageContent::new(image.data, image.mime_type))
        }));
    } else if !images.is_empty() {
        event_tx
            .unbounded_send(AgentEvent::Notice(
                "このエージェントは画像を受け取れないため、画像を除いて送りました".to_string(),
            ))
            .ok();
    }
    blocks.push(text.into());
    blocks
}

/// 権限リクエストが触る場所を、取れる所から全部集める（重複なし・出た順）。
///
/// `locations` が正だが、アダプタによっては権限リクエストの時点で空のまま来る（検索系は
/// 場所を rawInput の `path` にしか書かない）。取りこぼすと「場所が分からないので素通し」に
/// なるので、差分のパスと rawInput のよくあるキーも見る。
fn permission_paths(fields: &v1::ToolCallUpdateFields, diffs: &[PermissionDiff]) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    let mut push = |path: String| {
        if !path.is_empty() && !paths.contains(&path) {
            paths.push(path);
        }
    };
    for location in fields.locations.iter().flatten() {
        push(location.path.display().to_string());
    }
    for diff in diffs {
        push(diff.path.clone());
    }
    if let Some(serde_json::Value::Object(input)) = &fields.raw_input {
        for key in ["file_path", "path", "notebook_path"] {
            if let Some(serde_json::Value::String(path)) = input.get(key) {
                push(path.clone());
            }
        }
    }
    paths
}

/// ツールが触ったファイルのパス一覧を取り出す。
fn tool_locations(locations: &[v1::ToolCallLocation]) -> Vec<String> {
    locations
        .iter()
        .map(|location| location.path.display().to_string())
        .collect()
}

/// ツールの完了状態を bool へ（成功=Some(true) / 失敗=Some(false) / 進行中=None）。
fn tool_completed(status: v1::ToolCallStatus) -> Option<bool> {
    match status {
        v1::ToolCallStatus::Completed => Some(true),
        v1::ToolCallStatus::Failed => Some(false),
        _ => None,
    }
}

/// MCP の道具の呼び出しへの許可要求か。ACP には道具の出所の欄が無いので、アダプタが付ける印で見分ける:
/// codex-acp は要求全体の `_meta.is_mcp_tool_approval`（題名を付けず、先の `tool_call` と id で結ぶ）と
/// 呼び出し側の `_meta.is_mcp_tool_call`、rawInput の `server` + `tool`（codex-acp の MCP 呼び出しの形）。
/// Claude Code は MCP の道具を `mcp__<server>__<tool>` の題名で問うので、こちらは題名で足りる。
pub fn is_mcp_tool_request(request: &v1::RequestPermissionRequest) -> bool {
    let flag = |meta: Option<&v1::Meta>, key: &str| {
        meta.and_then(|meta| meta.get(key))
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    };
    flag(request.meta.as_ref(), "is_mcp_tool_approval")
        || flag(request.tool_call.meta.as_ref(), "is_mcp_tool_call")
        || request
            .tool_call
            .fields
            .raw_input
            .as_ref()
            .is_some_and(|raw| raw.get("server").is_some() && raw.get("tool").is_some())
}

async fn handle_permission_request(
    request: v1::RequestPermissionRequest,
    responder: acp::Responder<v1::RequestPermissionResponse>,
    event_tx: &mpsc::UnboundedSender<AgentEvent>,
) -> Result<(), acp::Error> {
    let title = request
        .tool_call
        .fields
        .title
        .clone()
        .unwrap_or_else(|| "ツールの実行許可".to_string());
    // 編集ツールなら差分が載る（diff レビュー用）。
    let diffs: Vec<PermissionDiff> = request
        .tool_call
        .fields
        .content
        .iter()
        .flatten()
        .filter_map(|content| match content {
            v1::ToolCallContent::Diff(diff) => Some(PermissionDiff {
                path: diff.path.display().to_string(),
                old_text: diff.old_text.clone(),
                new_text: diff.new_text.clone(),
            }),
            _ => None,
        })
        .collect();
    let kind = request.tool_call.fields.kind.map(map_tool_kind);
    let paths = permission_paths(&request.tool_call.fields, &diffs);
    let tool_call_id = request.tool_call.tool_call_id.0.to_string();
    let mcp_tool = is_mcp_tool_request(&request);
    // Diff の無いツール（Bash/Fetch/MCP）の実引数を承認前に必ず見せる（ACP #1979 / GHSA-f2g4）。
    // 編集系（Diff あり）は差分表示で内容が見えるので冗長回避のため省く。
    let raw_input = if diffs.is_empty() {
        request
            .tool_call
            .fields
            .raw_input
            .as_ref()
            .and_then(|value| serde_json::to_string_pretty(value).ok())
    } else {
        None
    };
    let options: Vec<PermissionChoice> = request
        .options
        .iter()
        .map(|option| PermissionChoice {
            label: option.name.clone(),
            kind: match option.kind {
                v1::PermissionOptionKind::AllowOnce => PermissionKind::Allow,
                v1::PermissionOptionKind::AllowAlways => PermissionKind::AllowAlways,
                v1::PermissionOptionKind::RejectOnce => PermissionKind::Reject,
                v1::PermissionOptionKind::RejectAlways => PermissionKind::RejectAlways,
                _ => PermissionKind::Other,
            },
        })
        .collect();

    let (respond_tx, mut respond_rx) = mpsc::unbounded::<usize>();
    event_tx
        .unbounded_send(AgentEvent::PermissionRequest {
            title,
            kind,
            paths,
            diffs,
            raw_input,
            options,
            tool_call_id,
            mcp_tool,
            respond: respond_tx,
        })
        .ok();

    // ユーザーの決定（選択肢の添字）を待つ。sender を drop されたら None＝キャンセル。
    let chosen = respond_rx.next().await;
    let outcome = match chosen.and_then(|index| request.options.get(index)) {
        Some(option) => v1::RequestPermissionOutcome::Selected(v1::SelectedPermissionOutcome::new(
            option.option_id.clone(),
        )),
        None => v1::RequestPermissionOutcome::Cancelled,
    };
    responder.respond(v1::RequestPermissionResponse::new(outcome))
}

/// AskUserQuestion 系ブリッジが「自由入力の Other 欄」に付ける `_meta` の印。ベンダ接頭辞を持たない
/// 共有キーで、Claude / Codex など複数のブリッジが同じ印を使う取り決めになっている。
/// この印が付いた選択肢無し string は**選択欄の付属品**なので、非対応判定ではなく読み飛ばす。
const CUSTOM_ANSWER_META_KEY: &str = "_askUserQuestionCustomAnswer";

/// ACP の Elicitation フォームを UI 非依存な [`ElicitationField`] 群へ簡約する。
/// **全プロパティが選択式（単一選択 = `enum` / `oneOf` 付き string、複数選択 = `anyOf` / `enum` 付き
/// array）の時だけ** `Some` を返す。テキスト・数値・真偽を含むフォームは、この UI では正しく入力を
/// 返せないので `None`＝非対応にする（呼び出し側が Decline する）。「選ばせる」に絞ることで、
/// 押せば答えになるカードだけを出す。
///
/// 例外は [`CUSTOM_ANSWER_META_KEY`] 印の Other 欄だけ。Claude Code の AskUserQuestion は
/// 質問ごとに「選択肢 + Other 欄」の 2 プロパティを送るため、Other 欄を非対応扱いにすると
/// **質問そのものが Decline されて UI に出ない**（＝エージェントの質問に答えられない）。
/// 印つき Other 欄は独立したフィールドにせず、付属先の選択欄の [`ElicitationField::custom_answer`]
/// に結び付ける（O17・UI は選択肢の下に入力欄を出す）。付属先が見つからない Other 欄は任意入力
/// なので読み飛ばす。
fn simplify_elicitation_form(schema: &v1::ElicitationSchema) -> Option<Vec<ElicitationField>> {
    if schema.properties.is_empty() {
        return None;
    }
    let mut fields = Vec::new();
    // 付属先の質問（選択欄の名前）→ Other 欄の名前。プロパティは名前順に来るので、選択欄より
    // 先に Other 欄が来ても結べるよう、最後にまとめて結ぶ。
    let mut custom_answers = std::collections::BTreeMap::new();
    for (name, property) in &schema.properties {
        let (options, multi, title) = match property {
            v1::ElicitationPropertySchema::String(string_schema) => {
                if is_custom_answer_field(string_schema) {
                    // 選択欄に付属する任意の Other 欄 — 独立した欄にはせず、非対応にもしない
                    if let Some(question) = custom_answer_question(name, string_schema) {
                        custom_answers.insert(question, name.clone());
                    }
                    continue;
                }
                let options = single_select_options(string_schema)?;
                (options, false, string_schema.title.clone())
            }
            v1::ElicitationPropertySchema::Array(array_schema) => {
                let options = multi_select_options(&array_schema.items)?;
                (options, true, array_schema.title.clone())
            }
            _ => return None, // 数値・真偽・未知の型が 1 つでもあれば非対応
        };
        if options.is_empty() {
            return None;
        }
        fields.push(ElicitationField {
            name: name.clone(),
            label: title.unwrap_or_else(|| name.clone()),
            options,
            multi,
            custom_answer: None,
        });
    }
    // Other 欄だけを読み飛ばした結果 0 件＝選ばせるものが無いフォーム。非対応として Decline に回す。
    if fields.is_empty() {
        return None;
    }
    for field in &mut fields {
        field.custom_answer = custom_answers.remove(&field.name);
    }
    Some(fields)
}

/// Other 欄がどの質問に付属するか。`_meta` の `questionId` を正とし、無ければ名前の
/// `<質問>_custom` 形から引く（Claude のブリッジは両方付ける・印だけのブリッジもあり得る）。
fn custom_answer_question(name: &str, schema: &v1::StringPropertySchema) -> Option<String> {
    let from_meta = schema
        .meta
        .as_ref()
        .and_then(|meta| meta.get(CUSTOM_ANSWER_META_KEY))
        .and_then(|marker| marker.get("questionId"))
        .and_then(|question| question.as_str());
    from_meta
        .or_else(|| name.strip_suffix("_custom"))
        .map(str::to_string)
}

/// 単一選択 string の選択肢（`oneOf` 優先・無ければ `enum`）。どちらも無い自由入力は `None`＝非対応。
fn single_select_options(schema: &v1::StringPropertySchema) -> Option<Vec<ElicitationChoice>> {
    if let Some(one_of) = &schema.one_of {
        return Some(one_of.iter().map(enum_option_choice).collect());
    }
    let enum_values = schema.enum_values.as_ref()?;
    Some(
        enum_values
            .iter()
            .map(|value| ElicitationChoice {
                value: value.clone(),
                title: value.clone(),
                description: None,
            })
            .collect(),
    )
}

/// 複数選択 array の選択肢（`items.anyOf` = タイトル付き / `items.enum` = 値のみ）。
/// 未知の items 形は `None`＝非対応（読めない選択肢を空カードで出さない）。
fn multi_select_options(items: &v1::MultiSelectItems) -> Option<Vec<ElicitationChoice>> {
    match items {
        v1::MultiSelectItems::Titled(titled) => {
            Some(titled.options.iter().map(enum_option_choice).collect())
        }
        v1::MultiSelectItems::String(strings) => Some(
            strings
                .values
                .iter()
                .map(|value| ElicitationChoice {
                    value: value.clone(),
                    title: value.clone(),
                    description: None,
                })
                .collect(),
        ),
        _ => None,
    }
}

fn enum_option_choice(option: &v1::EnumOption) -> ElicitationChoice {
    ElicitationChoice {
        value: option.value.clone(),
        title: option.title.clone(),
        description: option.description.clone(),
    }
}

/// 選択欄に付属する任意の「Other」自由入力欄か（`_meta` の共有印で判定）。
/// 選択肢を持つ string には印が付いていても選択欄として扱う（印だけで捨てない防御）。
fn is_custom_answer_field(schema: &v1::StringPropertySchema) -> bool {
    if schema.one_of.is_some() || schema.enum_values.is_some() {
        return false;
    }
    schema
        .meta
        .as_ref()
        .is_some_and(|meta| meta.contains_key(CUSTOM_ANSWER_META_KEY))
}

/// サブエージェントの手順の親（O17）: `_meta.claudeCode.parentToolUseId`。空文字は無いものとする。
fn subagent_parent(meta: Option<&v1::Meta>) -> Option<String> {
    meta?
        .get("claudeCode")?
        .get("parentToolUseId")?
        .as_str()
        .filter(|parent| !parent.is_empty())
        .map(str::to_string)
}

/// `session/request_elicitation`（選択肢付き質問）を UI へ橋渡しして応答する。form かつ全フィールドが
/// 単一選択の時だけ [`AgentEvent::ElicitationRequest`] を流し、UI の選択を Accept で返す。非対応な
/// フォーム（テキスト等を含む）は UI に出さず即 Decline する。UI が sender を drop したら Decline。
async fn handle_elicitation_request(
    request: v1::CreateElicitationRequest,
    responder: acp::Responder<v1::CreateElicitationResponse>,
    event_tx: &mpsc::UnboundedSender<AgentEvent>,
) -> Result<(), acp::Error> {
    let fields = match &request.mode {
        v1::ElicitationMode::Form(form) => simplify_elicitation_form(&form.requested_schema),
        _ => None,
    };
    let Some(fields) = fields else {
        return responder.respond(v1::CreateElicitationResponse::new(
            v1::ElicitationAction::Decline,
        ));
    };

    // 応答の型はフィールドの種類で決まる（単一選択 = string / 複数選択 = string の配列）。
    // fields はイベントへ渡して手放すので、名前 → 複数選択かの対応だけ先に控える。
    let multi_fields: std::collections::BTreeSet<String> = fields
        .iter()
        .filter(|field| field.multi)
        .map(|field| field.name.clone())
        .collect();

    let (respond_tx, mut respond_rx) = mpsc::unbounded::<Option<Vec<(String, Vec<String>)>>>();
    event_tx
        .unbounded_send(AgentEvent::ElicitationRequest {
            message: request.message.clone(),
            fields,
            respond: respond_tx,
        })
        .ok();

    // ユーザーの決定を待つ。Some(選択群)=Accept / None or drop=Decline。
    let action = match respond_rx.next().await.flatten() {
        Some(selections) => {
            let content: std::collections::BTreeMap<String, v1::ElicitationContentValue> =
                selections
                    .into_iter()
                    .map(|(name, values)| {
                        // 複数選択は 1 つしか選ばれていなくても配列で返す（スキーマの型に合わせる）。
                        let value = if multi_fields.contains(&name) {
                            v1::ElicitationContentValue::StringArray(values)
                        } else {
                            v1::ElicitationContentValue::from(
                                values.into_iter().next().unwrap_or_default(),
                            )
                        };
                        (name, value)
                    })
                    .collect();
            v1::ElicitationAction::Accept(v1::ElicitationAcceptAction::new().content(content))
        }
        None => v1::ElicitationAction::Decline,
    };
    responder.respond(v1::CreateElicitationResponse::new(action))
}

#[cfg(test)]
mod tests {
    /// SDK の `system/init` から claude.ai のコネクタだけを状態ごとに分ける（本人がオフにした物は数えない）。
    #[test]
    fn the_init_message_is_read_into_a_connector_report() {
        let message = serde_json::json!({
            "type": "system", "subtype": "init",
            "mcp_servers": [
                {"name": "claude.ai Gmail", "status": "connected"},
                {"name": "claude.ai Figma", "status": "pending"},
                {"name": "claude.ai Stripe", "status": "needs-auth"},
                {"name": "claude.ai Drive", "status": "failed"},
                {"name": "claude.ai Canva", "status": "disabled"},
                {"name": "necoder", "status": "connected"},
            ],
        });
        let report = super::connector_report(&message).expect("init");
        assert_eq!(report.connected, ["claude.ai Gmail"]);
        assert_eq!(report.pending, ["claude.ai Figma"]);
        assert_eq!(report.needs_auth, ["claude.ai Stripe"]);
        assert_eq!(report.failed, ["claude.ai Drive"]);
        assert!(!report.none_usable());
        let other = serde_json::json!({"type": "assistant"});
        assert!(super::connector_report(&other).is_none());
    }

    /// 起こし直すのは「あるはずなのに 1 つも使えない」時だけ。2 回やってもだめなら諦める。
    #[test]
    fn connectors_are_restarted_only_when_expected_and_missing() {
        use super::{judge_connectors, ConnectorReport, ConnectorVerdict};
        let empty = ConnectorReport::default();
        let failed = ConnectorReport {
            failed: vec!["claude.ai Gmail".to_string()],
            ..ConnectorReport::default()
        };
        let connecting = ConnectorReport {
            pending: vec!["claude.ai Gmail".to_string()],
            ..ConnectorReport::default()
        };
        assert_eq!(judge_connectors(&empty, true, 0), ConnectorVerdict::Restart);
        assert_eq!(
            judge_connectors(&failed, true, 1),
            ConnectorVerdict::Restart
        );
        assert_eq!(judge_connectors(&empty, true, 2), ConnectorVerdict::GiveUp);
        assert_eq!(judge_connectors(&empty, false, 0), ConnectorVerdict::Fine);
        assert_eq!(
            judge_connectors(&connecting, true, 0),
            ConnectorVerdict::Fine
        );
    }

    /// 偽エージェント: 1 本目のプロセスはコネクタの一覧が空の init を送り（取り損ねた状態）、
    /// 本文を 1 つ漏らしてから cancel を待つ。2 本目（`session/load`）は繋がった init と答えを返す。
    const AGENT_THAT_MISSES_CONNECTORS: &str = r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def chunk(sid, text):
    send({"jsonrpc": "2.0", "method": "session/update",
          "params": {"sessionId": sid,
                     "update": {"sessionUpdate": "agent_message_chunk",
                                "content": {"type": "text", "text": text}}}})

def init(sid, servers):
    send({"jsonrpc": "2.0", "method": "_claude/sdkMessage",
          "params": {"sessionId": sid,
                     "message": {"type": "system", "subtype": "init", "mcp_servers": servers}}})

loaded = False
pending = None
for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid,
              "result": {"protocolVersion": params.get("protocolVersion", 1),
                         "agentCapabilities": {"loadSession": True}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "s1"}})
    elif method == "session/load":
        loaded = True
        send({"jsonrpc": "2.0", "id": rid, "result": {}})
    elif method == "session/prompt":
        sid = params["sessionId"]
        text = params["prompt"][0]["text"]
        if not loaded:
            init(sid, [])
            chunk(sid, "leaked")
            pending = rid
        else:
            init(sid, [{"name": "claude.ai Gmail", "status": "connected"}])
            chunk(sid, "answer:" + text)
            send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
            sys.exit(0)
    elif method == "session/cancel" and pending is not None:
        send({"jsonrpc": "2.0", "id": pending, "result": {"stopReason": "cancelled"}})
        sys.exit(0)
"#;

    /// コネクタを取り損ねたプロセスは、ターンを畳んで起こし直し、同じ指示を送り直す。UI には
    /// 「起こし直す」の一言と最後の答えだけが届き、畳んだターンの本文・終端は届かない。
    #[test]
    fn a_session_that_missed_its_connectors_is_restarted_and_the_prompt_resent() {
        super::CONNECTORS_EXPECTED_FOR_TEST.set(Some(true));
        let preferences = SessionPreferences {
            preset: super::preset::SessionPreset {
                watch_connectors: true,
                ..super::preset::SessionPreset::default()
            },
            ..SessionPreferences::default()
        };
        let Some((outcome, events)) = run_fake_agent_until_session_ends(
            AGENT_THAT_MISSES_CONNECTORS,
            preferences,
            Some("Gmail を見て"),
        ) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        super::CONNECTORS_EXPECTED_FOR_TEST.set(None);
        outcome.expect("正常に畳む");
        let chunks: Vec<&str> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::AgentChunk(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(chunks, ["answer:Gmail を見て"], "{events:?}");
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, AgentEvent::ConnectorsReconnecting))
                .count(),
            1,
            "{events:?}"
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, AgentEvent::TurnEnded { .. }))
                .count(),
            1,
            "畳んだターンの終端は UI に届かない: {events:?}"
        );
        assert!(
            events.iter().any(|event| matches!(
                event,
                AgentEvent::SessionStarted { session_id, resumed: true, .. } if session_id == "s1"
            )),
            "同じ会話を session/load で引き継ぐ: {events:?}"
        );
    }

    #[test]
    fn a_restarted_fork_loads_the_copy_instead_of_forking_again() {
        let agent = AGENT_THAT_MISSES_CONNECTORS
            .replace(
                r#""agentCapabilities": {"loadSession": True}"#,
                r#""agentCapabilities": {"loadSession": True, "sessionCapabilities": {"fork": {}}}"#,
            )
            .replace("loaded = False\n", "loaded = False\nforks = []\n")
            .replace(
                "    elif method == \"session/load\":\n        loaded = True\n",
                concat!(
                    "    elif method == \"session/fork\":\n",
                    "        forks.append(params[\"sessionId\"])\n",
                    "        send({\"jsonrpc\": \"2.0\", \"id\": rid, \"result\": {\"sessionId\": \"s-fork\"}})\n",
                    "    elif method == \"session/load\":\n",
                    "        loaded = params[\"sessionId\"]\n",
                ),
            )
            .replace(
                r#"chunk(sid, "answer:" + text)"#,
                r#"chunk(sid, "answer:%s forks=%s load=%s" % (text, ",".join(forks), loaded))"#,
            );
        assert!(agent.contains("session/fork") && agent.contains("forks=%s"));
        super::CONNECTORS_EXPECTED_FOR_TEST.set(Some(true));
        let preferences = SessionPreferences {
            preset: super::preset::SessionPreset {
                watch_connectors: true,
                ..super::preset::SessionPreset::default()
            },
            fork: Some("source".into()),
            ..SessionPreferences::default()
        };
        let Some((outcome, events)) =
            run_fake_agent_until_session_ends(&agent, preferences, Some("続けて"))
        else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        super::CONNECTORS_EXPECTED_FOR_TEST.set(None);
        outcome.expect("正常に畳む");
        let chunks: Vec<&str> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::AgentChunk(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(chunks, ["answer:続けて forks= load=s-fork"], "{events:?}");
        let started: Vec<(&str, bool)> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::SessionStarted {
                    session_id,
                    resumed,
                    ..
                } => Some((session_id.as_str(), *resumed)),
                _ => None,
            })
            .collect();
        assert_eq!(started, [("s-fork", true), ("s-fork", true)], "{events:?}");
    }

    /// Claude はスレッドのモデルで起こす（起こし直すたびに `/model fable` → `/model opus` が会話へ
    /// 積もらない）。Claude 以外・接続つき・既定のままのスレッドには何も足さない。
    #[test]
    fn claude_is_launched_on_the_thread_model() {
        let claude = || {
            super::AgentCommand::new(
                "/usr/bin/npx".into(),
                vec!["@agentclientprotocol/claude-agent-acp@0.84.0".into()],
                "/tmp".into(),
            )
        };
        let wants = |model: &str| super::SessionPreferences {
            model: Some(model.to_string()),
            ..Default::default()
        };
        let env = super::launch_model_env(&claude(), &wants("opus[1m]"));
        assert_eq!(
            env.get("ANTHROPIC_MODEL").map(String::as_str),
            Some("opus[1m]")
        );
        assert!(super::launch_model_env(&claude(), &wants("default")).is_empty());
        assert!(super::launch_model_env(&claude(), &wants("Opus 5.5")).is_empty());
        assert!(
            super::launch_model_env(&claude(), &super::SessionPreferences::default()).is_empty()
        );
        let codex = super::AgentCommand::new("codex-acp".into(), Vec::new(), "/tmp".into());
        assert!(super::launch_model_env(&codex, &wants("gpt-6.1-sol")).is_empty());
    }

    /// 起動時のモデル指定は Chat・席が渡す制限や MCP を壊さず、既存の model だけを置き換える。
    #[test]
    fn codex_launch_model_preserves_preset_config() {
        for (path, args) in [
            ("/agents/codex-acp", Vec::new()),
            ("npx", vec!["@agentclientprotocol/codex-acp@2.6.0".into()]),
        ] {
            let command = AgentCommand::new(path.into(), args, "/tmp".into());
            let preferences = SessionPreferences {
                model: Some("gpt-6.1-sol".into()),
                ..Default::default()
            };
            let original = serde_json::json!({
                "model": "gpt-5.6-sol",
                "developer_instructions": "Chat の指示",
                "features": {"multi_agent": false},
                "mcp_servers": {"external": {"enabled": false}},
                "apps": {"_default": {"enabled": false}},
            });
            let mut spec =
                CommandSpec::new(path, "/tmp").envs([("CODEX_CONFIG", original.to_string())]);
            super::apply_codex_launch_model(&command, &preferences, &mut spec).expect("設定できる");
            let config: serde_json::Value =
                serde_json::from_str(&spec.env["CODEX_CONFIG"]).expect("JSON");
            let mut expected = original;
            expected["model"] = "gpt-6.1-sol".into();
            assert_eq!(config, expected);
        }
    }

    /// 未選択・表示名・別エージェントは既存の起動設定のまま。不正な JSON は黙って消さない。
    #[test]
    fn codex_launch_model_leaves_defaults_and_rejects_invalid_config() {
        let codex = AgentCommand::new("codex-acp".into(), Vec::new(), "/tmp".into());
        for model in [None, Some(""), Some("default"), Some("GPT-6.1 Sol")] {
            let preferences = SessionPreferences {
                model: model.map(str::to_owned),
                ..Default::default()
            };
            let mut spec = CommandSpec::new("codex-acp", "/tmp");
            super::apply_codex_launch_model(&codex, &preferences, &mut spec).expect("既定のまま");
            assert!(spec.env.is_empty());
        }
        let preferences = SessionPreferences {
            model: Some("gpt-6.1-sol".into()),
            ..Default::default()
        };
        let other = AgentCommand::new("other-acp".into(), Vec::new(), "/tmp".into());
        let mut spec = CommandSpec::new("other-acp", "/tmp");
        super::apply_codex_launch_model(&other, &preferences, &mut spec).expect("対象外");
        assert!(spec.env.is_empty());
        let connected = SessionPreferences {
            connection: Some(glm_for_claude_code()),
            ..preferences.clone()
        };
        super::apply_codex_launch_model(&codex, &connected, &mut spec).expect("接続の設定を保つ");
        assert!(spec.env.is_empty());
        for invalid in ["not json", "[]", "null", "\"private-config-value\""] {
            let mut spec = CommandSpec::new("codex-acp", "/tmp").envs([("CODEX_CONFIG", invalid)]);
            let error = super::apply_codex_launch_model(&codex, &preferences, &mut spec)
                .expect_err("不正な設定は知らせる");
            assert!(!format!("{error:#}").contains("private-config-value"));
            assert_eq!(spec.env["CODEX_CONFIG"], invalid);
        }
    }

    /// load 後に切り替えても遅い。別プロセスが session/load を受けた時点で選択モデルが
    /// CODEX_CONFIG に入り、Chat の制限も残っていることを確認する（モデル API は呼ばない）。
    #[test]
    fn codex_resume_receives_the_thread_model_before_loading() {
        const AGENT: &str = r#"
import json, os

def send(obj):
    print(json.dumps(obj), flush=True)

config = json.loads(os.environ.get("CODEX_CONFIG", "{}"))
for line in sys.stdin:
    msg = json.loads(line)
    method, rid = msg.get("method"), msg.get("id")
    if method == "initialize":
        result = {"protocolVersion": 1, "agentCapabilities": {"loadSession": True}}
    elif method in ("session/load", "session/new"):
        assert config.get("model") == "gpt-6.1-sol", "wrong startup model"
        assert config.get("features") == {"multi_agent": False}, "lost preset"
        result = {"sessionId": "previous"} if method == "session/new" else {}
    elif method == "session/prompt":
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "previous", "update": {"sessionUpdate": "agent_message_chunk",
            "content": {"type": "text", "text": config["model"]}}}})
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
        break
    else:
        continue
    send({"jsonrpc": "2.0", "id": rid, "result": result})
"#;
        let Some(mut command) = fake_agent_command(AGENT) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        // Python を起こしつつ、起動コマンドは codex-acp として識別させる。
        command.args.push("codex-acp".into());
        command
            .env
            .insert("CODEX_CONFIG".into(), r#"{"model":"gpt-5.6-sol"}"#.into());
        let mut preferences = SessionPreferences {
            model: Some("gpt-6.1-sol".into()),
            resume: Some("previous".into()),
            ..Default::default()
        };
        preferences.preset.env.insert(
            "CODEX_CONFIG".into(),
            r#"{"features":{"multi_agent":false}}"#.into(),
        );
        let (command_tx, command_rx) = mpsc::unbounded();
        let (event_tx, mut event_rx) = mpsc::unbounded();
        command_tx
            .unbounded_send(SessionCommand::Prompt("続き".into()))
            .expect("送れる");
        let (outcome, events) = futures::executor::block_on(async move {
            let session = run_session(command, preferences, command_rx, event_tx);
            let collect = async move {
                let mut events = Vec::new();
                while let Some(event) = event_rx.next().await {
                    events.push(event);
                }
                drop(command_tx);
                events
            };
            futures::join!(session, collect)
        });
        outcome.expect("同じモデルで再開できる");
        assert!(events.iter().any(|event| matches!(event,
            AgentEvent::SessionStarted { session_id, resumed: true, .. } if session_id == "previous"
        )), "{events:?}");
        assert!(
            events.iter().any(|event| matches!(event,
                AgentEvent::AgentChunk(text) if text == "gpt-6.1-sol"
            )),
            "{events:?}"
        );
    }

    /// 認証切れの判定: claude-agent-acp の実文言（OAuth 失効）と Codex/Copilot 系の定型句を拾い、
    /// API のストリーミング切断・タイムアウトなど**再ログインで直らない失敗**は拾わない。
    #[test]
    fn auth_failure_is_detected_from_agent_messages() {
        assert!(super::is_auth_failure(
            "Internal error: Failed to authenticate: OAuth session expired and could not be \
             refreshed: {\"errorKind\":\"authentication_failed\"}"
        ));
        assert!(super::is_auth_failure("Not logged in. Run `codex login`."));
        assert!(super::is_auth_failure("401 Unauthorized"));
        // ACP の `-32000` の定型文（Antigravity の `session/new` の実物）。
        assert!(super::is_auth_failure("Authentication required"));
        assert!(super::is_auth_failure(
            "Invalid API key · Please run /login"
        ));
        assert!(!super::is_auth_failure(
            "Internal error: API Error: Connection closed mid-response"
        ));
        assert!(!super::is_auth_failure(
            "ACP initialize が 30 秒応答しません（無言ハング）"
        ));
        assert!(!super::is_auth_failure("rate limit exceeded"));
    }

    /// セッション終了の判定: adapter の定型句（query ストリーム死亡・プロセス異常終了）だけを拾い、
    /// 認証切れやストリーミング切断など**同じセッションで再送できる失敗**は拾わない。
    #[test]
    fn session_ended_is_detected_from_adapter_messages() {
        assert!(super::is_session_ended(
            "Internal error: The Claude Agent session has ended. Please start a new session."
        ));
        assert!(super::is_session_ended(
            "Internal error: The Claude Agent process exited unexpectedly. Please start a new session."
        ));
        assert!(super::is_session_ended("Session not found"));
        assert!(!super::is_session_ended(
            "Internal error: Failed to authenticate: OAuth session expired and could not be refreshed"
        ));
        assert!(!super::is_session_ended(
            "Internal error: API Error: Connection closed mid-response"
        ));
    }

    /// 再ログインコマンドは実機検証済みの Claude / Codex に必ずある（案内文の空欄を防ぐ）。
    #[test]
    fn verified_agents_have_login_command() {
        let claude = super::AgentKind::by_label("Claude Code").expect("Claude Code");
        assert_eq!(claude.login_command(), Some("claude auth login"));
        let codex = super::AgentKind::by_label("Codex").expect("Codex");
        assert_eq!(codex.login_command(), Some("codex login"));
    }

    use super::*;

    #[test]
    fn claude_command_lookup_is_optional() {
        // PATH に無い環境でも None を返すだけ（パニックしない）
        let _ = AgentCommand::claude(".");
        assert!(find_in_path("definitely-not-a-real-binary-xyz").is_none());
    }

    /// レジストリの最小サンプル（claude だけ、組み込みより新しい版）。
    fn sample_registry() -> registry::Registry {
        registry::parse(
            r#"{"version":"1.0.0","agents":[
              {"id":"claude-acp","name":"Claude Code","version":"99.0.0","description":"",
               "distribution":{"npx":{"package":"@agentclientprotocol/claude-agent-acp@99.0.0",
                                      "env":{"FROM_REGISTRY":"1"}}}}
            ]}"#,
        )
        .expect("サンプルを読める")
    }

    fn claude() -> &'static AgentKind {
        AGENTS.iter().find(|a| a.id == "claude").expect("claude")
    }

    #[test]
    fn settings_command_wins_over_registry_and_catalog() {
        let settings = AgentOverride {
            command: Option::Some("definitely-not-a-real-agent-xyz".to_string()),
            args: vec!["--flag".to_string()],
            env: [("MY_KEY".to_string(), "v".to_string())]
                .into_iter()
                .collect(),
        };
        let resolved = claude()
            .resolve_command(".", Some(&settings), Some(&sample_registry()))
            .expect("設定があれば必ず解決する");
        // PATH に無い名前でもそのまま使う＝ユーザーの指定を勝手に捨てない。
        assert!(resolved.path.ends_with("definitely-not-a-real-agent-xyz"));
        assert_eq!(resolved.args.first().map(String::as_str), Some("--flag"));
        assert_eq!(resolved.env.get("MY_KEY").map(String::as_str), Some("v"));
        // レジストリの env は混ざらない（コマンドごと差し替えた＝レジストリは見ていない）。
        assert!(!resolved.env.contains_key("FROM_REGISTRY"));
    }

    #[test]
    fn registry_version_beats_the_builtin_catalog() {
        // npx が無い環境ではレジストリ経路に入れないので、その場合だけ skip する。
        if find_in_path("npx").is_none() {
            return;
        }
        let resolved = claude()
            .resolve_command(".", None, Some(&sample_registry()))
            .expect("レジストリから解決する");
        let spec = resolved.args.join(" ");
        // 組み込みは 0.73.0。レジストリの 99.0.0 が上限範囲として使われる。
        assert!(
            spec.contains("0.0.0 - 99.0.0"),
            "レジストリ版が使われていない: {spec}"
        );
        assert_eq!(
            resolved.env.get("FROM_REGISTRY").map(String::as_str),
            Some("1")
        );
    }

    /// レジストリの項目が binary と npx の両方を載せていても（claude-acp の今の形）、組み込みは npm の版を
    /// レジストリから取る。binary を先に選ぶ `launch()` で判断していた間は、組み込みの既定の版
    /// （0.73.0）に戻ったままだった（2026-11-19）。
    #[test]
    fn registry_npm_version_is_used_even_when_a_binary_is_listed() {
        if find_in_path("npx").is_none() {
            return;
        }
        // このマシンのキーで binary を載せる（別のキーだと、直す前でも npx が選ばれて試験にならない）。
        let Some(platform) = registry::platform_key() else {
            return;
        };
        let registry = registry::parse(&format!(
            r#"{{"version":"1.0.0","agents":[
              {{"id":"claude-acp","name":"Claude Agent","version":"99.0.0","description":"",
               "distribution":{{
                 "binary":{{"{platform}":{{"archive":"https://example.invalid/claude.zip",
                                           "cmd":"./claude-agent-acp"}}}},
                 "npx":{{"package":"@agentclientprotocol/claude-agent-acp@99.0.0"}}}}}}
            ]}}"#
        ))
        .expect("サンプルを読める");
        let entry = registry.agent("claude-acp").expect("在る");
        assert!(
            matches!(entry.launch(), Some(registry::Launch::Binary { .. })),
            "このマシンの起動は binary が先（前提）"
        );
        let resolved = claude()
            .resolve_command(".", None, Some(&registry))
            .expect("レジストリから解決する");
        let spec = resolved.args.join(" ");
        assert!(
            spec.contains("0.0.0 - 99.0.0"),
            "レジストリの npm の版が使われていない: {spec}"
        );
    }

    #[test]
    fn registry_env_only_override_keeps_registry_command() {
        if find_in_path("npx").is_none() {
            return;
        }
        // `type: "registry"` 相当＝command は無く env だけ。
        let settings = AgentOverride {
            command: None,
            args: Vec::new(),
            env: [("EXTRA".to_string(), "yes".to_string())]
                .into_iter()
                .collect(),
        };
        let resolved = claude()
            .resolve_command(".", Some(&settings), Some(&sample_registry()))
            .expect("解決する");
        assert!(resolved.args.join(" ").contains("0.0.0 - 99.0.0"));
        // レジストリの env と設定の env が両方載る。
        assert_eq!(
            resolved.env.get("FROM_REGISTRY").map(String::as_str),
            Some("1")
        );
        assert_eq!(resolved.env.get("EXTRA").map(String::as_str), Some("yes"));
    }

    /// 無いファイルを指す絶対パスだけを「無い」と決める。在るファイル・名前だけの指定・空・未設定は
    /// 触らない。`spec.env` の値がこのプロセスの環境より先（空で上書きしてあれば、継いだ値は見ない）。
    #[test]
    fn a_missing_claude_executable_is_judged_from_the_value_the_child_receives() {
        let root = std::env::temp_dir();
        let present = root.join("necoder-present-claude");
        let gone = root.join("necoder-gone-claude");
        let judge = |configured: Option<&Path>, inherited: Option<&Path>| {
            super::missing_claude_executable(
                configured.and_then(Path::to_str),
                inherited.and_then(Path::to_str),
                |path| path == present,
            )
        };
        assert_eq!(judge(None, Some(&gone)), Some(gone.clone()));
        assert_eq!(judge(Some(&gone), None), Some(gone.clone()));
        assert_eq!(judge(Some(&gone), Some(&present)), Some(gone.clone()));
        // 在るファイルはそのまま使う。
        assert_eq!(judge(None, Some(&present)), None);
        assert_eq!(judge(Some(&present), Some(&gone)), None);
        // 空で上書きしてあれば「指定なし」（継いだ値へ戻らない）。
        assert_eq!(judge(Some(Path::new("")), Some(&gone)), None);
        // 未設定と、名前だけの指定（子の PATH で探される）。
        assert_eq!(judge(None, None), None);
        assert_eq!(judge(None, Some(Path::new("claude"))), None);
    }

    /// 無いファイルを指す `CLAUDE_CODE_EXECUTABLE` は空にして渡す（アダプタは同梱の Claude Code で起きる）。
    /// 在るファイルを指す指定と、Claude 以外のアダプタには触らない。
    #[test]
    fn a_dead_claude_executable_override_is_blanked_for_the_claude_adapter_only() {
        let directory = tempfile::tempdir().expect("一時フォルダを作れる");
        let present = directory.path().join("claude");
        std::fs::write(&present, "").expect("書ける");
        let gone = directory.path().join("removed").join("claude");
        let host = LocalHost::shared();
        let claude = AgentCommand::new("claude-agent-acp".into(), Vec::new(), "/tmp".into());
        let codex = AgentCommand::new("codex-acp".into(), Vec::new(), "/tmp".into());
        let spec_pointing_at = |target: &Path| {
            CommandSpec::new("agent", "/tmp").envs([(
                super::CLAUDE_EXECUTABLE_ENV,
                target.to_string_lossy().into_owned(),
            )])
        };

        let mut spec = spec_pointing_at(&gone);
        assert_eq!(
            super::ignore_missing_claude_executable(host.as_ref(), &claude, &mut spec),
            Some(gone.clone())
        );
        assert_eq!(spec.env[super::CLAUDE_EXECUTABLE_ENV], "");

        let mut spec = spec_pointing_at(&present);
        assert_eq!(
            super::ignore_missing_claude_executable(host.as_ref(), &claude, &mut spec),
            None
        );
        assert_eq!(
            spec.env[super::CLAUDE_EXECUTABLE_ENV],
            present.to_string_lossy()
        );

        let mut spec = spec_pointing_at(&gone);
        assert_eq!(
            super::ignore_missing_claude_executable(host.as_ref(), &codex, &mut spec),
            None
        );
        assert_eq!(
            spec.env[super::CLAUDE_EXECUTABLE_ENV],
            gone.to_string_lossy()
        );
    }

    /// 無いファイルを指す `CLAUDE_CODE_EXECUTABLE`（launchd の環境に残った古い指定など）で Claude の
    /// セッションを止めない。アダプタには空の値が渡り、会話に 1 行知らせる。本物のアダプタは、渡された
    /// パスを起こそうとして `session/new` で失敗していた（2026-11-19 実機）。
    #[test]
    fn a_dead_claude_executable_override_does_not_stop_the_session() {
        const AGENT: &str = r#"
import json, os

def send(obj):
    print(json.dumps(obj), flush=True)

for line in sys.stdin:
    msg = json.loads(line)
    method, rid = msg.get("method"), msg.get("id")
    if method == "initialize":
        result = {"protocolVersion": 1, "agentCapabilities": {}}
    elif method == "session/new":
        # 空の値でも未設定でもよい（消えたパスが届かないことだけを見る）。
        assert not os.environ.get("CLAUDE_CODE_EXECUTABLE"), "dead override reached the adapter"
        result = {"sessionId": "s1"}
    elif method == "session/prompt":
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": "s1", "update": {"sessionUpdate": "agent_message_chunk",
            "content": {"type": "text", "text": "started"}}}})
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
        break
    else:
        continue
    send({"jsonrpc": "2.0", "id": rid, "result": result})
"#;
        let Some(mut command) = fake_agent_command(AGENT) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        // Python を起こしつつ、起動コマンドは claude-agent-acp として識別させる。
        command.args.push("claude-agent-acp".into());
        let directory = tempfile::tempdir().expect("一時フォルダを作れる");
        let gone = directory.path().join("removed").join("claude");
        command.env.insert(
            super::CLAUDE_EXECUTABLE_ENV.into(),
            gone.to_string_lossy().into_owned(),
        );
        let (command_tx, command_rx) = mpsc::unbounded();
        let (event_tx, mut event_rx) = mpsc::unbounded();
        command_tx
            .unbounded_send(SessionCommand::Prompt("始めて".into()))
            .expect("送れる");
        let (outcome, events) = futures::executor::block_on(async move {
            let session = run_session(command, SessionPreferences::default(), command_rx, event_tx);
            let collect = async move {
                let mut events = Vec::new();
                while let Some(event) = event_rx.next().await {
                    events.push(event);
                }
                drop(command_tx);
                events
            };
            futures::join!(session, collect)
        });
        outcome.expect("指定が無い時と同じように始まる");
        assert!(
            events.iter().any(|event| matches!(event,
                AgentEvent::AgentChunk(text) if text == "started"
            )),
            "{events:?}"
        );
        // この試験だけが知らせを出す（他の試験は指定を渡さず、試験はプロセスの環境を見ない）。
        let gone = gone.to_string_lossy();
        assert!(
            events.iter().any(|event| matches!(event,
                AgentEvent::Notice(message) if message.contains(gone.as_ref())
            )),
            "{events:?}"
        );
    }

    #[test]
    fn falls_back_to_catalog_without_registry() {
        // レジストリが無くても（オフライン初回など）組み込みカタログで解決を試みる。
        // PATH 事情で None になり得るが、パニックしないことと版が組み込みであることを見る。
        if let Some(resolved) = claude().resolve_command(".", None, None) {
            let spec = resolved.args.join(" ");
            if spec.contains("claude-agent-acp") {
                assert!(
                    spec.contains("0.73.0"),
                    "組み込み版が使われていない: {spec}"
                );
            }
        }
    }

    #[test]
    fn npm_spec_becomes_bounded_range() {
        // scope 付き: 末尾の `@` だけが版の区切り（先頭の scope `@` は触らない）。
        assert_eq!(
            bounded_npm_spec("@agentclientprotocol/codex-acp@1.8.0"),
            "@agentclientprotocol/codex-acp@0.0.0 - 1.8.0"
        );
        // scope 無し。
        assert_eq!(bounded_npm_spec("cline@3.0.60"), "cline@0.0.0 - 3.0.60");
        // 版指定が無いものは常に最新のまま（`opencode-ai`）。
        assert_eq!(bounded_npm_spec("opencode-ai"), "opencode-ai");
        // scope だけで版が無い形も壊さない。
        assert_eq!(bounded_npm_spec("@scope/name"), "@scope/name");
        // タグ指定（数字で始まらない）は上限を二重に付けない。
        assert_eq!(bounded_npm_spec("pkg@latest"), "pkg@latest");
    }

    #[test]
    fn every_pinned_agent_package_survives_bounding() {
        // カタログの全 package が範囲化しても空にならない＝npx へ渡せる形であること。
        for agent in AGENTS {
            let Some(package) = agent.package else {
                continue;
            };
            let bounded = bounded_npm_spec(package);
            assert!(!bounded.is_empty(), "{}: 空の spec", agent.id);
            assert!(
                bounded.starts_with(package.split('@').next().unwrap_or(package))
                    || bounded.starts_with('@'),
                "{}: パッケージ名が壊れた: {bounded}",
                agent.id
            );
        }
    }

    #[test]
    fn elicitation_single_select_is_supported_others_declined() {
        use serde_json::json;
        // oneOf 付き string（4 択質問）= 対応。ラベル・選択肢が正しく簡約される。
        let schema: v1::ElicitationSchema = serde_json::from_value(json!({
            "type": "object",
            "properties": {
                "answer": {
                    "type": "string",
                    "title": "方針",
                    "oneOf": [
                        {"const": "a", "title": "案A", "description": "説明A"},
                        {"const": "b", "title": "案B"}
                    ]
                }
            }
        }))
        .expect("schema をパースできる");
        let fields = simplify_elicitation_form(&schema).expect("単一選択フォームは対応");
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].name, "answer");
        assert_eq!(fields[0].label, "方針");
        assert_eq!(fields[0].options.len(), 2);
        assert_eq!(fields[0].options[0].value, "a");
        assert_eq!(fields[0].options[0].title, "案A");
        assert_eq!(fields[0].options[0].description.as_deref(), Some("説明A"));

        // enum（タイトル無し単一選択）も対応＝値がそのまま表示名になる。
        let enum_schema: v1::ElicitationSchema = serde_json::from_value(json!({
            "type": "object",
            "properties": { "size": {"type": "string", "enum": ["S", "M", "L"]} }
        }))
        .expect("schema をパースできる");
        let enum_fields = simplify_elicitation_form(&enum_schema).expect("enum も対応");
        assert_eq!(enum_fields[0].options.len(), 3);
        assert_eq!(enum_fields[0].options[1].title, "M");

        // boolean を含む＝この UI では正しく返せないので非対応（呼び出し側が Decline）。
        let bool_schema: v1::ElicitationSchema = serde_json::from_value(json!({
            "type": "object",
            "properties": { "ok": {"type": "boolean"} }
        }))
        .expect("schema をパースできる");
        assert!(simplify_elicitation_form(&bool_schema).is_none());

        // 選択肢の無い自由入力 string も非対応（テキスト入力になるため）。
        let text_schema: v1::ElicitationSchema = serde_json::from_value(json!({
            "type": "object",
            "properties": { "note": {"type": "string"} }
        }))
        .expect("schema をパースできる");
        assert!(simplify_elicitation_form(&text_schema).is_none());
    }

    /// Claude Code の AskUserQuestion がそのまま届く形。質問ごとに「選択欄 + 任意の Other 欄」の
    /// 2 プロパティが来るので、Other 欄で非対応にすると質問が UI に出ない（実際に出なかった）。
    #[test]
    fn ask_user_question_custom_answer_field_is_skipped_not_rejected() {
        use serde_json::json;
        let schema: v1::ElicitationSchema = serde_json::from_value(json!({
            "type": "object",
            "properties": {
                "question_0": {
                    "type": "string",
                    "title": "PDF の見せ方",
                    "oneOf": [
                        {"const": "A: アプリ内タブ", "title": "A: アプリ内タブ", "description": "OS の WebView に載せる"},
                        {"const": "B: 外部アプリ", "title": "B: 外部アプリ"}
                    ]
                },
                "question_0_custom": {
                    "type": "string",
                    "title": "Other",
                    "description": "Type your own answer instead of choosing an option above (optional).",
                    "_meta": {
                        "_askUserQuestionCustomAnswer": {
                            "questionId": "question_0",
                            "isCustomAnswer": true
                        }
                    }
                }
            }
        }))
        .expect("schema をパースできる");
        let fields = simplify_elicitation_form(&schema).expect("Other 欄つきでも質問は出せる");
        assert_eq!(fields.len(), 1, "Other 欄は選択欄として数えない");
        assert_eq!(fields[0].name, "question_0");
        assert_eq!(fields[0].label, "PDF の見せ方");
        assert_eq!(fields[0].options.len(), 2);
        assert_eq!(
            fields[0].custom_answer.as_deref(),
            Some("question_0_custom"),
            "Other 欄は付属先の質問に結ぶ（O17・自由入力欄を出す）"
        );

        // 印が無いただの自由入力なら従来どおり非対応（返せない入力を勝手に握り潰さない）。
        let unmarked: v1::ElicitationSchema = serde_json::from_value(json!({
            "type": "object",
            "properties": {
                "question_0": {"type": "string", "enum": ["a", "b"]},
                "free": {"type": "string", "title": "自由記述"}
            }
        }))
        .expect("schema をパースできる");
        assert!(simplify_elicitation_form(&unmarked).is_none());

        // multiSelect の質問（`type: array` + `items.anyOf`）も対応する。
        // ここを弾いていた間は「複数選んでください」系の質問がまるごと UI に出なかった。
        let multi: v1::ElicitationSchema = serde_json::from_value(json!({
            "type": "object",
            "properties": {
                "question_0": {
                    "type": "array",
                    "title": "入れる機能",
                    "items": {"anyOf": [
                        {"const": "検索", "title": "検索", "description": "全文検索"},
                        {"const": "Git", "title": "Git"}
                    ]}
                },
                "question_0_custom": {
                    "type": "string",
                    "_meta": {"_askUserQuestionCustomAnswer": {"isCustomAnswer": true}}
                }
            }
        }))
        .expect("schema をパースできる");
        let multi_fields = simplify_elicitation_form(&multi).expect("複数選択も対応");
        assert_eq!(multi_fields.len(), 1);
        assert!(multi_fields[0].multi, "複数選択として印を付ける");
        assert_eq!(
            multi_fields[0].custom_answer.as_deref(),
            Some("question_0_custom"),
            "questionId が無ければ名前の <質問>_custom 形で結ぶ"
        );
        assert_eq!(multi_fields[0].label, "入れる機能");
        assert_eq!(multi_fields[0].options.len(), 2);
        assert_eq!(
            multi_fields[0].options[0].description.as_deref(),
            Some("全文検索")
        );

        // タイトル無しの複数選択（items.enum）も値がそのまま表示名になる。
        let plain_multi: v1::ElicitationSchema = serde_json::from_value(json!({
            "type": "object",
            "properties": {
                "tags": {"type": "array", "items": {"type": "string", "enum": ["a", "b", "c"]}}
            }
        }))
        .expect("schema をパースできる");
        let plain = simplify_elicitation_form(&plain_multi).expect("items.enum も対応");
        assert!(plain[0].multi);
        assert_eq!(plain[0].options[2].title, "c");
        assert!(
            plain[0].custom_answer.is_none(),
            "Other 欄の無い質問は入力欄を出さない"
        );

        // Other 欄しか無い＝選ばせるものが無いので非対応。
        let only_custom: v1::ElicitationSchema = serde_json::from_value(json!({
            "type": "object",
            "properties": {
                "question_0_custom": {
                    "type": "string",
                    "_meta": {"_askUserQuestionCustomAnswer": {"isCustomAnswer": true}}
                }
            }
        }))
        .expect("schema をパースできる");
        assert!(simplify_elicitation_form(&only_custom).is_none());
    }

    /// Other 欄の結び先（O17）: `questionId` を名前より優先し、名前順で選択欄より先に来ても結ぶ。
    /// 付属先の無い Other 欄は捨てる（任意入力なので、読み飛ばしても答えは作れる）。
    #[test]
    fn custom_answer_fields_attach_to_their_question() {
        use serde_json::json;
        let schema: v1::ElicitationSchema = serde_json::from_value(json!({
            "type": "object",
            "properties": {
                "a_note": {
                    "type": "string",
                    "_meta": {"_askUserQuestionCustomAnswer": {"questionId": "z_pick"}}
                },
                "z_pick": {"type": "string", "enum": ["x", "y"]},
                "other_custom": {
                    "type": "string",
                    "_meta": {"_askUserQuestionCustomAnswer": {"isCustomAnswer": true}}
                }
            }
        }))
        .expect("schema をパースできる");
        let fields = simplify_elicitation_form(&schema).expect("選択欄が 1 つある");
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].name, "z_pick");
        assert_eq!(fields[0].custom_answer.as_deref(), Some("a_note"));
    }

    /// 回帰テスト: `session/prompt` がエラー応答（例: API のストリーミング切断「Connection
    /// closed mid-response」）で終わっても、セッションは死なず**そのターンだけ** Failed で畳まれ、
    /// 同じセッションで次の prompt が完走すること。かつては `Session::send_prompt` が応答ハンドラを
    /// 接続内タスクに spawn していたため、エラーが接続ドライバごと落として「ACP セッションが
    /// 異常終了」になっていた。偽エージェント（python3 の改行区切り JSON-RPC）で再現する。
    #[test]
    fn prompt_error_fails_turn_but_keeps_session() {
        const FAKE_AGENT: &str = r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

prompts = 0
for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid,
              "result": {"protocolVersion": params.get("protocolVersion", 1)}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "sess-1"}})
    elif method == "session/prompt":
        prompts += 1
        if prompts == 1:
            send({"jsonrpc": "2.0", "id": rid,
                  "error": {"code": -32603,
                            "message": "Internal error: API Error: Connection closed mid-response"}})
        else:
            send({"jsonrpc": "2.0", "method": "session/update",
                  "params": {"sessionId": "sess-1",
                             "update": {"sessionUpdate": "agent_message_chunk",
                                        "content": {"type": "text", "text": "recovered"}}}})
            send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
"#;
        let Some(python) = find_in_path("python3") else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        let cwd = std::env::current_dir().expect("cwd");
        let command = AgentCommand::new(python, vec!["-c".into(), FAKE_AGENT.into()], cwd);
        let (command_tx, command_rx) = mpsc::unbounded();
        let (event_tx, mut event_rx) = mpsc::unbounded();
        command_tx
            .unbounded_send(SessionCommand::Prompt("1回目".into()))
            .expect("send");

        let events = futures::executor::block_on(async move {
            let session = run_session(command, SessionPreferences::default(), command_rx, event_tx);
            let scenario = async move {
                let mut seen = Vec::new();
                // 1 ターン目: エラー応答 → Failed（終端）。ここでセッションはまだ生きている。
                loop {
                    let event = event_rx.next().await.expect("イベントが途切れた");
                    let failed = matches!(event, AgentEvent::Failed(_));
                    seen.push(event);
                    if failed {
                        break;
                    }
                }
                // 同じセッションへ再送 → 今度は完走する。command_tx はターン完走**後**に
                // drop する（ターン中に閉じるとループが畳まれて途中終了してしまう）。
                command_tx
                    .unbounded_send(SessionCommand::Prompt("2回目".into()))
                    .expect("再送 send");
                loop {
                    let event = event_rx.next().await.expect("イベントが途切れた");
                    let ended = matches!(event, AgentEvent::TurnEnded { .. });
                    seen.push(event);
                    if ended {
                        break;
                    }
                }
                drop(command_tx);
                seen
            };
            let (outcome, seen) = futures::join!(session, scenario);
            outcome.expect("セッションは正常終了する");
            seen
        });

        // 先頭はセッション開始（新規・id は偽エージェントの "sess-1"）。
        match &events[0] {
            AgentEvent::SessionStarted {
                session_id,
                resumed,
                ..
            } => {
                assert_eq!(session_id, "sess-1");
                assert!(!resumed);
            }
            other => panic!("SessionStarted を期待: {other:?}"),
        }
        assert!(matches!(events[1], AgentEvent::TurnStarted), "{events:?}");
        match &events[2] {
            AgentEvent::Failed(message) => assert!(
                message.contains("Connection closed mid-response"),
                "{message}"
            ),
            other => panic!("Failed を期待: {other:?}"),
        }
        assert!(matches!(events[3], AgentEvent::TurnStarted), "{events:?}");
        match &events[4] {
            AgentEvent::AgentChunk(text) => assert_eq!(text, "recovered"),
            other => panic!("AgentChunk を期待: {other:?}"),
        }
        assert!(
            matches!(
                events[5],
                AgentEvent::TurnEnded {
                    reason: TurnEnd::Completed
                }
            ),
            "{events:?}"
        );
        assert_eq!(events.len(), 6, "{events:?}");
    }

    /// 偽エージェントを走らせ、イベントチャネルが閉じるまで（＝セッションが終わるまで）の
    /// 全イベントと `run_session` の結果を返す。transport 断系のテストの共通土台。
    /// 偽エージェントの stdio を **UTF-8 に固定する**前置き。
    ///
    /// Python は Windows で stdin/stdout を**ロケールの符号**（US の runner なら cp1252）で読み書き
    /// する。ACP の線を流れる日本語は UTF-8 なので、そのままだと復号できないバイト
    /// （`こ` = E3 81 93 の `0x81` など）が `surrogateescape` で孤立サロゲートに化け、エージェントが
    /// 返す JSON をこちらが読めなくなる（Windows CI の `lone leading surrogate in hex escape`・
    /// 2026-09-19）。**mac では再現しない**ので、偽エージェントを足すときは必ずここを通すこと。
    const FAKE_AGENT_UTF8: &str = "import sys\nsys.stdin.reconfigure(encoding='utf-8')\n\
sys.stdout.reconfigure(encoding='utf-8')\n";

    fn fake_agent_command(script: &str) -> Option<AgentCommand> {
        let python = find_in_path("python3")?;
        let cwd = std::env::current_dir().expect("cwd");
        let script = format!("{FAKE_AGENT_UTF8}{script}");
        Some(AgentCommand::new(python, vec!["-c".into(), script], cwd))
    }

    fn run_fake_agent_until_session_ends(
        script: &str,
        preferences: SessionPreferences,
        first_prompt: Option<&str>,
    ) -> Option<(Result<()>, Vec<AgentEvent>)> {
        let command = fake_agent_command(script)?;
        let (command_tx, command_rx) = mpsc::unbounded();
        let (event_tx, mut event_rx) = mpsc::unbounded();
        if let Some(prompt) = first_prompt {
            command_tx
                .unbounded_send(SessionCommand::Prompt(prompt.into()))
                .expect("send");
        }
        Some(futures::executor::block_on(async move {
            let session = run_session(command, preferences, command_rx, event_tx);
            let collect = async move {
                let mut seen = Vec::new();
                // 送信ハンドルは握ったまま。セッションが**自分から**終わることを検証する。
                while let Some(event) = event_rx.next().await {
                    seen.push(event);
                }
                drop(command_tx);
                seen
            };
            futures::join!(session, collect)
        }))
    }

    /// 起動してすぐ落ちたエージェント（stderr に理由を書いて exit 1）: 終了コードと stderr の末尾を
    /// `ExitedAtStartup` で流し、同じ理由のエラーで戻る。エラーの文（ログや保存される transcript に
    /// 載る側）には stderr を入れない。渡した env の秘密らしい値と鍵の形は伏せる。
    #[test]
    fn an_agent_that_exits_at_startup_reports_its_stderr() {
        let script = r#"
import os, sys
sys.stderr.write("error: DEEPSEEK_API_KEY is invalid\n")
sys.stderr.write("got key " + os.environ.get("DEEPSEEK_API_KEY", "") + "\n")
sys.stderr.write("Authorization: Bearer abcdefghijklmnopqrstu\n")
sys.stderr.flush()
sys.exit(1)
"#;
        let Some(mut command) = fake_agent_command(script) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        command.env.insert(
            "DEEPSEEK_API_KEY".to_string(),
            "ds-0123456789abcdef".to_string(),
        );
        let (command_tx, command_rx) = mpsc::unbounded();
        let (event_tx, mut event_rx) = mpsc::unbounded();
        let (outcome, events) = futures::executor::block_on(async move {
            let session = run_session(command, SessionPreferences::default(), command_rx, event_tx);
            let collect = async move {
                let mut seen = Vec::new();
                while let Some(event) = event_rx.next().await {
                    seen.push(event);
                }
                drop(command_tx);
                seen
            };
            futures::join!(session, collect)
        });
        let Err(error) = outcome else {
            panic!("起動してすぐ落ちたら Err で戻る");
        };
        let exited = error
            .downcast_ref::<AgentExited>()
            .expect("理由の型（AgentExited）で戻る");
        assert_eq!(exited.code, Some(1));
        assert_eq!(
            exited.stderr,
            vec![
                "error: DEEPSEEK_API_KEY is invalid".to_string(),
                "got key ••••".to_string(),
                "Authorization: Bearer ••••".to_string(),
            ]
        );
        let text = format!("{error:#}");
        assert!(
            !text.contains("invalid") && !text.contains("Bearer"),
            "エラーの文に stderr を入れない: {text}"
        );
        assert!(
            events.iter().any(|event| matches!(
                event,
                AgentEvent::ExitedAtStartup(seen) if seen == exited
            )),
            "画面へ出す分を流す: {events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, AgentEvent::SessionStarted { .. })),
            "セッションは開いていない"
        );
    }

    /// 伏せ字: 渡した env のうち秘密らしい名前の値・よく知られた鍵の形・`Bearer` の次の語。秘密でない
    /// 名前の値（モデル・置き場）と短い語は残す（理由を読むのに要る）。
    #[test]
    fn secrets_in_stderr_are_masked() {
        let env: BTreeMap<String, String> = [
            ("OPENAI_API_KEY", "sk-live-abcdef123456"),
            ("OPENAI_MODEL", "gpt-5-codex"),
            ("CLAUDE_CONFIG_DIR", "/Users/me/.claude-work"),
            ("MY_TOKEN", "short"),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
        let masked = mask_secrets(
            vec![
                "key=sk-live-abcdef123456 model=gpt-5-codex dir=/Users/me/.claude-work".to_string(),
                "token ghp_0123456789abcdef0123 and sk-12".to_string(),
                "header \"Authorization: bearer eyJhbGciOiJIUzI1NiJ9\"".to_string(),
                "short value is short".to_string(),
            ],
            &env,
        );
        assert_eq!(
            masked,
            vec![
                "key=•••• model=gpt-5-codex dir=/Users/me/.claude-work".to_string(),
                "token •••• and sk-12".to_string(),
                "header \"Authorization: bearer ••••\"".to_string(),
                "short value is short".to_string(),
            ]
        );
    }

    /// 偽エージェント: `session/prompt` を受けた瞬間にプロセスごと消える（SSH 切断で remote の
    /// エージェントが SIGHUP で死ぬのと同じ見え方＝ stdout が EOF になる）。
    const AGENT_THAT_DIES_ON_PROMPT: &str = r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid,
              "result": {"protocolVersion": params.get("protocolVersion", 1)}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "sess-1"}})
    elif method == "session/prompt":
        sys.exit(0)
"#;

    /// 回帰テスト（2026-09-08）: ターン中に transport が閉じたら、そのターンだけでなく
    /// **セッションごと**終わる。以前は「そのターンだけ Failed」でセッションを維持していたため、
    /// 送るたびに「Incoming transport closed」が即返るゾンビになっていた。
    #[test]
    fn transport_close_during_prompt_ends_session() {
        let Some((outcome, events)) = run_fake_agent_until_session_ends(
            AGENT_THAT_DIES_ON_PROMPT,
            SessionPreferences::default(),
            Some("1回目"),
        ) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        outcome.expect("transport 断は異常終了ではなく、畳んで正常に戻る");
        assert!(
            matches!(events[0], AgentEvent::SessionStarted { .. }),
            "{events:?}"
        );
        assert!(matches!(events[1], AgentEvent::TurnStarted), "{events:?}");
        assert!(
            matches!(events.last(), Some(AgentEvent::SessionLost)),
            "最後は SessionLost（Failed ではない）: {events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, AgentEvent::Failed(_))),
            "transport 断を Failed として二重に報告しない: {events:?}"
        );
    }

    /// 偽エージェント: ACP でログインする。`GATE` の要求だけログインするまで `-32000` で断る。
    /// `oauth` は標準エラーへ URL を出してから通り、`bad` は理由つきで断る。
    const AGENT_THAT_NEEDS_LOGIN: &str = r#"
import json, sys, time
logged_in = False
GATE = "GATE_METHOD"

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def refuse(rid):
    send({"jsonrpc": "2.0", "id": rid,
          "error": {"code": -32000, "message": "Authentication required"}})

for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid, "result": {
            "protocolVersion": params.get("protocolVersion", 1),
            "agentCapabilities": {"loadSession": True,
                                  "sessionCapabilities": {"fork": {}}},
            "authMethods": [
                {"id": "oauth", "name": "Log in with Google", "description": "x"},
                {"id": "bad", "name": "Broken method"}]}})
    elif method == "authenticate":
        if params.get("methodId") == "bad":
            send({"jsonrpc": "2.0", "id": rid, "error": {
                "code": -32000, "message": "Authentication required",
                "data": {"message": "API key is not set"}}})
        else:
            sys.stderr.write("Open the following link: https://accounts.example/auth?state=1\n")
            sys.stderr.flush()
            time.sleep(0.7)
            logged_in = True
            send({"jsonrpc": "2.0", "id": rid, "result": {}})
    elif method == GATE and not logged_in:
        refuse(rid)
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "sess-new"}})
    elif method == "session/load":
        send({"jsonrpc": "2.0", "id": rid, "result": {}})
    elif method == "session/fork":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "sess-fork"}})
    elif method == "session/prompt":
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
"#;

    /// [`AGENT_THAT_NEEDS_LOGIN`] を、イベントへの反応（`react`）で進める。反応が `Err(())` を返したら
    /// 送信路を捨てて終わる（UI のやめる操作と同じ）。
    fn drive_login_agent(
        gate: &str,
        preferences: SessionPreferences,
        mut react: impl FnMut(&AgentEvent) -> std::result::Result<Option<SessionCommand>, ()>,
    ) -> Option<(Result<()>, Vec<AgentEvent>)> {
        let script = AGENT_THAT_NEEDS_LOGIN.replace("GATE_METHOD", gate);
        let command = fake_agent_command(&script)?;
        let (command_tx, command_rx) = mpsc::unbounded();
        let (event_tx, mut event_rx) = mpsc::unbounded();
        command_tx
            .unbounded_send(SessionCommand::Prompt("やあ".into()))
            .expect("send");
        Some(futures::executor::block_on(async move {
            let session = run_session(command, preferences, command_rx, event_tx);
            let collect = async move {
                let mut command_tx = Some(command_tx);
                let mut seen = Vec::new();
                while let Some(event) = event_rx.next().await {
                    match react(&event) {
                        Ok(Some(next)) => {
                            if let Some(command_tx) = &command_tx {
                                command_tx.unbounded_send(next).expect("send");
                            }
                        }
                        Ok(None) => {}
                        Err(()) => command_tx = None,
                    }
                    seen.push(event);
                }
                seen
            };
            futures::join!(session, collect)
        }))
    }

    fn with_login_prompt() -> SessionPreferences {
        SessionPreferences {
            login_prompt: true,
            ..Default::default()
        }
    }

    /// 未ログインで `session/new` を断られたら、方式を見せて待つ。送った prompt は捨てて知らせ、
    /// 断られた方式は理由つきで選び直せて、通ったら開き直す。
    #[test]
    fn a_logged_out_agent_offers_its_login_methods_and_opens_after_login() {
        let mut tried_bad = false;
        let Some((outcome, events)) =
            drive_login_agent("session/new", with_login_prompt(), |event| match event {
                AgentEvent::AuthRequired { detail: None, .. } if !tried_bad => {
                    tried_bad = true;
                    Ok(Some(SessionCommand::Authenticate("bad".into())))
                }
                AgentEvent::AuthRequired {
                    detail: Some(_), ..
                } => Ok(Some(SessionCommand::Authenticate("oauth".into()))),
                AgentEvent::AuthLoginCompleted => {
                    Ok(Some(SessionCommand::Prompt("もう一度".into())))
                }
                AgentEvent::TurnEnded { .. } => Err(()),
                _ => Ok(None),
            })
        else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        outcome.expect("ログイン後は正常に進む");
        let choices = events
            .iter()
            .find_map(|event| match event {
                AgentEvent::AuthRequired { choices, .. } => Some(choices.clone()),
                _ => None,
            })
            .expect("方式を見せる");
        assert_eq!(
            choices,
            vec![
                AuthChoice {
                    id: "oauth".into(),
                    name: "Log in with Google".into()
                },
                AuthChoice {
                    id: "bad".into(),
                    name: "Broken method".into()
                },
            ]
        );
        assert!(
            events.iter().any(|event| matches!(
                event,
                AgentEvent::AuthRequired { detail: Some(detail), .. } if detail == "API key is not set"
            )),
            "断られた理由は data.message を出す: {events:?}"
        );
        assert!(
            events.iter().any(|event| matches!(
                event,
                AgentEvent::AuthLoginUrl(url) if url == "https://accounts.example/auth?state=1"
            )),
            "標準エラーの URL を拾う: {events:?}"
        );
        let position =
            |wanted: fn(&AgentEvent) -> bool| events.iter().position(wanted).expect("届く");
        assert!(
            position(|event| matches!(event, AgentEvent::AuthLoginCompleted))
                < position(|event| matches!(event, AgentEvent::SessionStarted { .. })),
            "{events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, AgentEvent::Failed(_))),
            "ログイン待ちは失敗として出さない: {events:?}"
        );
    }

    /// ログインを待つ呼び手でなければ、従来どおりエラーで戻る（誰も答えないのに待ち続けない）。
    #[test]
    fn without_a_login_prompt_auth_required_is_a_plain_failure() {
        let Some((outcome, events)) =
            drive_login_agent("session/new", SessionPreferences::default(), |_| Ok(None))
        else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        outcome.expect_err("失敗で戻る");
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, AgentEvent::AuthRequired { .. })),
            "{events:?}"
        );
    }

    /// ログインの途中で UI が送信路を捨てたら、ブラウザを待たずに終わる。
    #[test]
    fn dropping_the_session_while_waiting_for_login_ends_it() {
        let Some((outcome, events)) =
            drive_login_agent("session/new", with_login_prompt(), |event| match event {
                AgentEvent::AuthRequired { .. } => Err(()),
                _ => Ok(None),
            })
        else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        outcome.expect("やめるのは異常終了ではない");
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, AgentEvent::SessionStarted { .. })),
            "{events:?}"
        );
    }

    /// 開いたセッションで prompt を断られたら、失敗を出してから方式を見せ、同じセッションでログインする。
    #[test]
    fn a_prompt_refused_for_login_offers_the_methods_on_the_open_session() {
        let Some((outcome, events)) =
            drive_login_agent("session/prompt", with_login_prompt(), |event| match event {
                AgentEvent::AuthRequired { .. } => {
                    Ok(Some(SessionCommand::Authenticate("oauth".into())))
                }
                AgentEvent::AuthLoginCompleted => Err(()),
                _ => Ok(None),
            })
        else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        outcome.expect("正常に終わる");
        let failed = events
            .iter()
            .position(|event| matches!(event, AgentEvent::Failed(_)))
            .expect("失敗を出す");
        let offered = events
            .iter()
            .position(|event| matches!(event, AgentEvent::AuthRequired { .. }))
            .expect("方式を見せる");
        assert!(failed < offered, "{events:?}");
        assert!(
            events
                .iter()
                .any(|event| matches!(event, AgentEvent::AuthLoginCompleted)),
            "{events:?}"
        );
    }

    #[test]
    fn a_fork_refused_for_login_is_retried_after_login() {
        let preferences = SessionPreferences {
            login_prompt: true,
            fork: Some("sess-source".into()),
            ..Default::default()
        };
        let Some((outcome, events)) =
            drive_login_agent("session/fork", preferences, |event| match event {
                AgentEvent::AuthRequired { .. } => {
                    Ok(Some(SessionCommand::Authenticate("oauth".into())))
                }
                AgentEvent::SessionStarted { .. } => Err(()),
                _ => Ok(None),
            })
        else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        outcome.expect("正常に終わる");
        assert!(
            events.iter().any(|event| matches!(
                event,
                AgentEvent::SessionStarted {
                    session_id,
                    resumed: true,
                    ..
                } if session_id == "sess-fork"
            )),
            "{events:?}"
        );
    }

    /// 未ログインで `session/load` を断られても会話を捨てない。ログインしてから読み直す。
    #[test]
    fn a_load_refused_for_login_is_retried_after_login() {
        let preferences = SessionPreferences {
            login_prompt: true,
            resume: Some("sess-old".into()),
            ..Default::default()
        };
        let Some((outcome, events)) =
            drive_login_agent("session/load", preferences, |event| match event {
                AgentEvent::AuthRequired { .. } => {
                    Ok(Some(SessionCommand::Authenticate("oauth".into())))
                }
                AgentEvent::SessionStarted { .. } => Err(()),
                _ => Ok(None),
            })
        else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        outcome.expect("正常に終わる");
        assert!(
            events.iter().any(|event| matches!(
                event,
                AgentEvent::SessionStarted {
                    session_id,
                    resumed: true,
                    ..
                } if session_id == "sess-old"
            )),
            "{events:?}"
        );
    }

    /// 偽エージェント: `session/new` に答えた直後に消える（待機中の切断）。
    const AGENT_THAT_DIES_WHILE_IDLE: &str = r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid,
              "result": {"protocolVersion": params.get("protocolVersion", 1)}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "sess-1"}})
        sys.exit(0)
"#;

    /// 待機中（prompt を送っていない）に transport が閉じても、次の送信を待たずに SessionLost が
    /// 届いてセッションが終わる。UI はこれで送信前に「切れている」と表示できる。
    #[test]
    fn transport_close_while_idle_ends_session() {
        let Some((outcome, events)) = run_fake_agent_until_session_ends(
            AGENT_THAT_DIES_WHILE_IDLE,
            SessionPreferences::default(),
            None,
        ) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        outcome.expect("待機中の transport 断も正常に畳む");
        assert!(
            matches!(events[0], AgentEvent::SessionStarted { .. }),
            "{events:?}"
        );
        assert!(
            matches!(events.last(), Some(AgentEvent::SessionLost)),
            "{events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, AgentEvent::TurnStarted)),
            "prompt を送っていないのでターンは始まらない: {events:?}"
        );
    }

    /// 偽エージェント（`LOAD_CAP` を true/false に置換して使う）: `loadSession` の広告有無で
    /// `session/load` が使われるかが変わる。load 時は履歴の再生（古いチャンク）を流してから応答する。
    /// prompt 応答には受けた method の順を埋め込む＝どちらの経路を通ったかを本文で検証できる。
    const AGENT_WITH_LOAD_SESSION: &str = r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

seen = []
for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params") or {}
    seen.append(method)
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid,
              "result": {"protocolVersion": params.get("protocolVersion", 1),
                         "agentCapabilities": {"loadSession": LOAD_CAP}}})
    elif method == "session/load":
        sid = params["sessionId"]
        send({"jsonrpc": "2.0", "method": "session/update",
              "params": {"sessionId": sid,
                         "update": {"sessionUpdate": "agent_message_chunk",
                                    "content": {"type": "text", "text": "old history"}}}})
        send({"jsonrpc": "2.0", "id": rid, "result": {}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "fresh"}})
    elif method == "session/prompt":
        send({"jsonrpc": "2.0", "method": "session/update",
              "params": {"sessionId": params["sessionId"],
                         "update": {"sessionUpdate": "agent_message_chunk",
                                    "content": {"type": "text",
                                                "text": "order=" + ",".join(seen)}}}})
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
        sys.exit(0)
"#;

    fn resume_scenario(load_advertised: bool) -> Option<Vec<AgentEvent>> {
        // python の真偽値は大文字（json.dumps が JSON の true/false へ直す）。
        let script = AGENT_WITH_LOAD_SESSION
            .replace("LOAD_CAP", if load_advertised { "True" } else { "False" });
        let preferences = SessionPreferences {
            resume: Some("prev-1".into()),
            ..SessionPreferences::default()
        };
        let (outcome, events) =
            run_fake_agent_until_session_ends(&script, preferences, Some("続き"))?;
        outcome.expect("セッションは正常終了する");
        Some(events)
    }

    /// `loadSession` を広告するエージェントには `session/load` で前回の id を渡し、同じ会話を
    /// 引き継ぐ。load 中に再生される履歴は transcript に流さない（二重表示しない）。
    #[test]
    fn resume_loads_previous_session_and_skips_replayed_history() {
        let Some(events) = resume_scenario(true) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        match &events[0] {
            AgentEvent::SessionStarted {
                session_id,
                resumed,
                ..
            } => {
                assert_eq!(session_id, "prev-1");
                assert!(resumed, "session/load で引き継いだ");
            }
            other => panic!("SessionStarted を期待: {other:?}"),
        }
        let chunks: Vec<&str> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::AgentChunk(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            chunks,
            vec!["order=initialize,session/load,session/prompt"],
            "再生された履歴（old history）は流れず、session/new も呼ばれない: {events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, AgentEvent::HistoryReplayed { .. })),
            "頼まれていない再生は畳んで渡さない: {events:?}"
        );
    }

    /// 偽エージェント: `session/load` で CLI の会話らしい履歴（発話・本文・ツール・思考・サブエージェントの
    /// 内側）を再生してから応答し、そのまま消える（prompt は受けない＝送らないことの確認も兼ねる）。
    const AGENT_THAT_REPLAYS_A_CONVERSATION: &str = r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def update(sid, body):
    send({"jsonrpc": "2.0", "method": "session/update",
          "params": {"sessionId": sid, "update": body}})

for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid,
              "result": {"protocolVersion": params.get("protocolVersion", 1),
                         "agentCapabilities": {"loadSession": True}}})
    elif method == "session/load":
        sid = params["sessionId"]
        update(sid, {"sessionUpdate": "user_message_chunk", "messageId": "u1",
                     "content": {"type": "text", "text": "README を直して"}})
        update(sid, {"sessionUpdate": "agent_thought_chunk", "messageId": "a1",
                     "content": {"type": "text", "text": "考え中"}})
        update(sid, {"sessionUpdate": "agent_message_chunk", "messageId": "a1",
                     "content": {"type": "text", "text": "読みます。"}})
        update(sid, {"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Read README.md",
                     "kind": "read", "status": "pending"})
        update(sid, {"sessionUpdate": "user_message_chunk",
                     "_meta": {"claudeCode": {"parentToolUseId": "toolu_9"}},
                     "content": {"type": "text", "text": "サブエージェントへの指示"}})
        update(sid, {"sessionUpdate": "tool_call_update", "toolCallId": "t1",
                     "status": "completed"})
        update(sid, {"sessionUpdate": "agent_message_chunk", "messageId": "a2",
                     "content": {"type": "text", "text": "直しました。"}})
        update(sid, {"sessionUpdate": "session_info_update", "title": "README の修正"})
        send({"jsonrpc": "2.0", "id": rid, "result": {}})
        sys.exit(0)
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "fresh"}})
    elif method == "session/prompt":
        sys.exit(3)
"#;

    /// エージェント側の過去の会話を開く（O15）: `replay_history` なら、load が再生した履歴を
    /// transcript の項目に畳んで `SessionStarted` の直前に 1 回渡す。状態（会話名）は従来どおり流す。
    #[test]
    fn replay_history_hands_the_replayed_conversation_to_the_ui() {
        let preferences = SessionPreferences {
            resume: Some("cli-session".into()),
            replay_history: true,
            ..SessionPreferences::default()
        };
        let Some((outcome, events)) =
            run_fake_agent_until_session_ends(AGENT_THAT_REPLAYS_A_CONVERSATION, preferences, None)
        else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        outcome.expect("load の後に消えても正常に畳む");
        let replayed_at = events
            .iter()
            .position(|event| matches!(event, AgentEvent::HistoryReplayed { .. }))
            .expect("再生を渡す");
        let started_at = events
            .iter()
            .position(|event| matches!(event, AgentEvent::SessionStarted { resumed: true, .. }))
            .expect("load で引き継いだ");
        assert!(replayed_at < started_at, "{events:?}");
        let AgentEvent::HistoryReplayed { items, omitted } = &events[replayed_at] else {
            unreachable!("上で位置を確かめた");
        };
        assert_eq!(*omitted, 0);
        let described: Vec<String> = items
            .iter()
            .map(|item| match item {
                history::ReplayItem::User(text) => format!("user:{text}"),
                history::ReplayItem::Agent(text) => format!("agent:{text}"),
                history::ReplayItem::Tool(info) => format!(
                    "tool:{}:{:?}",
                    info.title.as_deref().unwrap_or(""),
                    info.completed
                ),
            })
            .collect();
        assert_eq!(
            described,
            vec![
                "user:README を直して",
                "agent:読みます。",
                "tool:Read README.md:Some(true)",
                "agent:直しました。",
            ]
        );
        assert!(
            events.iter().any(|event| matches!(
                event,
                AgentEvent::TitleChanged(Some(title)) if title == "README の修正"
            )),
            "会話名は状態として流れる: {events:?}"
        );
        assert!(
            !events.iter().any(|event| matches!(
                event,
                AgentEvent::AgentChunk(_) | AgentEvent::ToolStarted(_) | AgentEvent::TurnStarted
            )),
            "再生の本文は live のイベントとしては流さない・prompt は送らない: {events:?}"
        );
    }

    /// 偽エージェント（`LIST_CAP` を置換して使う）: `session/list` を広告し、cwd の会話を 3 ページで
    /// 返す（2 ページ目は空＝codex-acp の「ページ内だけの絞り込み」）。`session/new` と prompt は拒む。
    const AGENT_WITH_SESSION_LIST: &str = r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        caps = {"loadSession": True}
        if LIST_CAP:
            caps["sessionCapabilities"] = {"list": {}}
        send({"jsonrpc": "2.0", "id": rid,
              "result": {"protocolVersion": params.get("protocolVersion", 1),
                         "agentCapabilities": caps}})
    elif method == "session/list":
        cwd = params.get("cwd")
        cursor = params.get("cursor")
        if cursor is None:
            result = {"sessions": [{"sessionId": "a", "cwd": cwd, "title": "最初の会話",
                                    "updatedAt": "2026-09-20T10:00:00.000Z"}],
                      "nextCursor": "p2"}
        elif cursor == "p2":
            result = {"sessions": [], "nextCursor": "p3"}
        else:
            result = {"sessions": [{"sessionId": "b", "cwd": cwd,
                                    "updatedAt": "2026-09-25T10:00:00Z"}]}
        send({"jsonrpc": "2.0", "id": rid, "result": result})
    else:
        send({"jsonrpc": "2.0", "id": rid,
              "error": {"code": -32601, "message": "unexpected " + str(method)}})
"#;

    fn list_scenario(list_advertised: bool) -> Option<Result<history::SessionListing>> {
        let script = AGENT_WITH_SESSION_LIST
            .replace("LIST_CAP", if list_advertised { "True" } else { "False" });
        let command = fake_agent_command(&script)?;
        let cwd = command.cwd.clone();
        Some(futures::executor::block_on(history::list_sessions_on(
            LocalHost::shared(),
            command,
            cwd,
            50,
        )))
    }

    /// 一覧（O15）: 広告があれば `session/list` を cursor が尽きるまで読む（空のページも越える）。
    /// `session/new` も prompt も送らない（送ると偽エージェントがエラーを返して失敗になる）。
    #[test]
    fn list_sessions_reads_every_page_without_starting_a_session() {
        let Some(outcome) = list_scenario(true) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        let history::SessionListing::Listed(sessions) = outcome.expect("一覧を読める") else {
            panic!("広告しているので一覧が返る");
        };
        let ids: Vec<&str> = sessions
            .iter()
            .map(|session| session.session_id.as_str())
            .collect();
        assert_eq!(ids, vec!["a", "b"]);
        assert_eq!(sessions[0].title.as_deref(), Some("最初の会話"));
        assert_eq!(sessions[1].title, None);
        assert_eq!(sessions[1].updated_at_ms, Some(1_790_330_400_000));
        let cwd = std::env::current_dir().expect("cwd");
        assert_eq!(sessions[0].cwd, cwd, "cwd を渡して絞り込ませる");
    }

    /// 広告の無いエージェントには `session/list` を送らない（一覧を出せない、と分かる形で返す）。
    #[test]
    fn list_sessions_reports_agents_without_the_capability() {
        let Some(outcome) = list_scenario(false) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        assert_eq!(
            outcome.expect("失敗ではない"),
            history::SessionListing::Unsupported
        );
    }

    /// 広告が無ければ前回 id があっても `session/new`（引き継がず・失敗もしない）。
    #[test]
    fn resume_falls_back_to_new_session_when_load_is_not_advertised() {
        let Some(events) = resume_scenario(false) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        match &events[0] {
            AgentEvent::SessionStarted {
                session_id,
                resumed,
                ..
            } => {
                assert_eq!(session_id, "fresh");
                assert!(!resumed);
            }
            other => panic!("SessionStarted を期待: {other:?}"),
        }
        let chunks: Vec<&str> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::AgentChunk(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            chunks,
            vec!["order=initialize,session/new,session/prompt"],
            "{events:?}"
        );
    }

    /// 使う前に `FORK_CAPS` と `FORK_FAILS` を差し替える。
    const AGENT_THAT_FORKS: &str = r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

order = []
source = None
for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params") or {}
    order.append(method)
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid,
              "result": {"protocolVersion": params.get("protocolVersion", 1),
                         "agentCapabilities": {"loadSession": True,
                                               "sessionCapabilities": FORK_CAPS}}})
    elif method == "session/fork":
        source = params.get("sessionId")
        if FORK_FAILS:
            send({"jsonrpc": "2.0", "id": rid,
                  "error": {"code": -32602, "message": "Session source not found"}})
        else:
            send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "forked"}})
    elif method in ("session/new", "session/load"):
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "fresh"}})
    elif method == "session/prompt":
        text = "order=" + ",".join(order) + " source=" + str(source)
        send({"jsonrpc": "2.0", "method": "session/update",
              "params": {"sessionId": params["sessionId"],
                         "update": {"sessionUpdate": "agent_message_chunk",
                                    "content": {"type": "text", "text": text}}}})
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
        sys.exit(0)
"#;

    fn fork_scenario(fork_advertised: bool, fork_fails: bool) -> Option<(String, bool, String)> {
        let script = AGENT_THAT_FORKS
            .replace(
                "FORK_CAPS",
                if fork_advertised {
                    r#"{"fork": {}}"#
                } else {
                    "{}"
                },
            )
            .replace("FORK_FAILS", if fork_fails { "True" } else { "False" });
        let preferences = SessionPreferences {
            fork: Some("source".to_string()),
            resume: Some("previous".to_string()),
            ..SessionPreferences::default()
        };
        let (outcome, events) =
            run_fake_agent_until_session_ends(&script, preferences, Some("やあ"))?;
        outcome.expect("セッションは正常終了する");
        let (session_id, resumed) = events
            .iter()
            .find_map(|event| match event {
                AgentEvent::SessionStarted {
                    session_id,
                    resumed,
                    ..
                } => Some((session_id.clone(), *resumed)),
                _ => None,
            })
            .expect("SessionStarted が届く");
        let reply = events
            .iter()
            .find_map(|event| match event {
                AgentEvent::AgentChunk(text) => Some(text.clone()),
                _ => None,
            })
            .expect("エージェントの応答が届く");
        Some((session_id, resumed, reply))
    }

    #[test]
    fn fork_opens_a_copy_of_the_source_session() {
        let Some((session_id, resumed, reply)) = fork_scenario(true, false) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        assert_eq!(session_id, "forked");
        assert!(resumed, "複製した会話は引き継いだ扱い");
        assert_eq!(
            reply,
            "order=initialize,session/fork,session/prompt source=source"
        );
    }

    #[test]
    fn fork_falls_back_to_new_session_when_not_advertised() {
        let Some((session_id, resumed, reply)) = fork_scenario(false, false) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        assert_eq!(session_id, "fresh");
        assert!(!resumed);
        assert_eq!(
            reply,
            "order=initialize,session/new,session/prompt source=None"
        );
    }

    #[test]
    fn a_refused_fork_starts_a_new_session_without_loading() {
        let Some((session_id, resumed, reply)) = fork_scenario(true, true) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        assert_eq!(session_id, "fresh");
        assert!(!resumed);
        assert_eq!(
            reply,
            "order=initialize,session/fork,session/new,session/prompt source=source"
        );
    }

    /// 偽エージェント（`LOAD_CAP` を置換して使う）: `session/new` / `session/load` で受け取った
    /// `_meta` を、どちらの method で受けたかと一緒に prompt 応答へ載せる。キーが無ければ `null`。
    const AGENT_THAT_ECHOES_META: &str = r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

received = {}
for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid,
              "result": {"protocolVersion": params.get("protocolVersion", 1),
                         "agentCapabilities": {"loadSession": LOAD_CAP}}})
    elif method in ("session/new", "session/load"):
        received = {"method": method, "has_meta": "_meta" in params, "meta": params.get("_meta")}
        result = {} if method == "session/load" else {"sessionId": "fresh"}
        send({"jsonrpc": "2.0", "id": rid, "result": result})
    elif method == "session/prompt":
        send({"jsonrpc": "2.0", "method": "session/update",
              "params": {"sessionId": params["sessionId"],
                         "update": {"sessionUpdate": "agent_message_chunk",
                                    "content": {"type": "text",
                                                "text": json.dumps(received, sort_keys=True)}}}})
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
        sys.exit(0)
"#;

    fn echoed_session_params(
        preferences: SessionPreferences,
        load_advertised: bool,
    ) -> Option<serde_json::Value> {
        let script = AGENT_THAT_ECHOES_META
            .replace("LOAD_CAP", if load_advertised { "True" } else { "False" });
        echoed_params_from(&script, preferences)
    }

    fn echoed_params_from(
        script: &str,
        preferences: SessionPreferences,
    ) -> Option<serde_json::Value> {
        let (outcome, events) =
            run_fake_agent_until_session_ends(script, preferences, Some("やあ"))?;
        outcome.expect("セッションは正常終了する");
        let echoed = events
            .iter()
            .find_map(|event| match event {
                AgentEvent::AgentChunk(text) => Some(text.as_str()),
                _ => None,
            })
            .expect("エージェントが受け取った params が返る");
        Some(serde_json::from_str(echoed).expect("JSON で返る"))
    }

    fn chat_like_preset() -> preset::SessionPreset {
        preset::SessionPreset {
            system_prompt: Some("質問には会話で答える".to_string()),
            tools: Some(vec!["Read".to_string(), "Write".to_string()]),
            setting_sources: Some(Vec::new()),
            ..preset::SessionPreset::default()
        }
    }

    /// プリセットの `_meta` は **`session/new` と `session/load` の両方**に同じ形で乗る。
    /// load 側に載せ忘れると、再起動して会話を再開した瞬間に Chat がコーディングエージェントへ戻る
    /// （アダプタは `loadSession` でも `params._meta` からセッションを組み立てる）。
    #[test]
    fn the_preset_meta_rides_on_both_new_and_load() {
        let expected = serde_json::Value::Object(chat_like_preset().to_meta().expect("meta"));

        let fresh = SessionPreferences {
            preset: chat_like_preset(),
            ..SessionPreferences::default()
        };
        let Some(received) = echoed_session_params(fresh, true) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        assert_eq!(received["method"], "session/new", "{received}");
        assert_eq!(received["meta"], expected, "{received}");

        let resumed = SessionPreferences {
            preset: chat_like_preset(),
            resume: Some("prev-1".into()),
            ..SessionPreferences::default()
        };
        let received = echoed_session_params(resumed, true).expect("python3 は上で確認済み");
        assert_eq!(received["method"], "session/load", "{received}");
        assert_eq!(received["meta"], expected, "{received}");
    }

    /// プリセットが空なら `_meta` キーごと送らない（`null` も送らない）＝既存のスレッドは線の上で不変。
    #[test]
    fn no_preset_means_no_meta_key_on_the_wire() {
        let Some(received) = echoed_session_params(SessionPreferences::default(), false) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        assert_eq!(received["method"], "session/new", "{received}");
        assert_eq!(received["has_meta"], false, "{received}");
    }

    /// Claude には、ターンの外で続いている仕事の知らせを頼む。再開（`session/load`）で頼み忘れると、
    /// 再開した会話だけ、待っている間に止まる。
    #[test]
    fn claude_is_asked_to_relay_its_background_work() {
        // 起動コマンドに名前があれば claude-agent-acp と見なされる（[`AgentCommand::is_claude_adapter`]）。
        let script = format!(
            "# claude-agent-acp\n{}",
            AGENT_THAT_ECHOES_META.replace("LOAD_CAP", "True")
        );
        for (resume, method) in [(None, "session/new"), (Some("prev-1"), "session/load")] {
            let preferences = SessionPreferences {
                resume: resume.map(str::to_string),
                ..SessionPreferences::default()
            };
            let Some(received) = echoed_params_from(&script, preferences) else {
                eprintln!("python3 が PATH に無いためスキップ");
                return;
            };
            assert_eq!(received["method"], method, "{received}");
            assert_eq!(
                received["meta"],
                serde_json::Value::Object(background::watch(None)),
                "{received}"
            );
        }
    }

    /// 偽エージェント（`PROVIDERS_CAP` を置換して使う）: 受け取った method の順、`providers/set` の
    /// params、プロセスの env（接続に関わる名前だけ）を prompt 応答に載せる（issue #38 H3）。
    const AGENT_THAT_REPORTS_CONNECTION: &str = r#"
import json, os, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

NAMES = ["ANTHROPIC_BASE_URL", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY", "HTTPS_PROXY",
         "NODE_OPTIONS", "CARGO_TARGET_DIR", "ZHIPU_API_KEY", "OPENCODE_CONFIG_CONTENT"]
seen = []
provider = None
for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params") or {}
    if method:
        seen.append(method)
    if method == "initialize":
        caps = {"loadSession": True}
        if PROVIDERS_CAP:
            caps["providers"] = {}
        send({"jsonrpc": "2.0", "id": rid,
              "result": {"protocolVersion": params.get("protocolVersion", 1),
                         "agentCapabilities": caps}})
    elif method == "providers/set":
        provider = params
        if REJECT_SET:
            send({"jsonrpc": "2.0", "id": rid,
                  "error": {"code": -32602,
                            "message": "Invalid params: baseUrl must be a non-empty absolute http(s) URL."}})
        else:
            send({"jsonrpc": "2.0", "id": rid, "result": {}})
    elif method in ("session/new", "session/load"):
        result = {} if method == "session/load" else {"sessionId": "fresh"}
        send({"jsonrpc": "2.0", "id": rid, "result": result})
    elif method == "session/prompt":
        report = {"seen": seen, "provider": provider,
                  "env": {name: os.environ.get(name) for name in NAMES}}
        send({"jsonrpc": "2.0", "method": "session/update",
              "params": {"sessionId": params["sessionId"],
                         "update": {"sessionUpdate": "agent_message_chunk",
                                    "content": {"type": "text",
                                                "text": json.dumps(report, sort_keys=True)}}}})
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
        sys.exit(0)
"#;

    /// GLM の接続を Claude Code に渡す時の形（`providers/set` の宛先と、広告しない時の env）。
    fn glm_for_claude_code() -> connections::ConnectionLaunch {
        let connection = connections::Connection {
            id: "glm".into(),
            name: "GLM".into(),
            preset: "zai-coding-plan".into(),
            protocol: connections::Protocol::Anthropic,
            base_url: "https://api.z.ai/api/anthropic".into(),
        };
        connections::Harness::ClaudeCode
            .launch(&connection, Some("sk-connection-key"))
            .expect("渡せる")
    }

    /// 偽エージェントを `cwd` で走らせ、エージェントが prompt 応答に載せた報告と全イベントを返す。
    fn connection_report(
        providers_advertised: bool,
        preferences: SessionPreferences,
        cwd: Option<&Path>,
    ) -> Option<(serde_json::Value, Vec<AgentEvent>)> {
        let script = AGENT_THAT_REPORTS_CONNECTION
            .replace(
                "PROVIDERS_CAP",
                if providers_advertised {
                    "True"
                } else {
                    "False"
                },
            )
            .replace("REJECT_SET", "False");
        let mut command = fake_agent_command(&script)?;
        if let Some(cwd) = cwd {
            command.cwd = cwd.to_path_buf();
        }
        let (command_tx, command_rx) = mpsc::unbounded();
        let (event_tx, mut event_rx) = mpsc::unbounded();
        command_tx
            .unbounded_send(SessionCommand::Prompt("やあ".into()))
            .expect("send");
        let (outcome, events) = futures::executor::block_on(async move {
            let session = run_session(command, preferences, command_rx, event_tx);
            let collect = async move {
                let mut seen = Vec::new();
                while let Some(event) = event_rx.next().await {
                    seen.push(event);
                }
                drop(command_tx);
                seen
            };
            futures::join!(session, collect)
        });
        outcome.expect("セッションは正常終了する");
        let report = events
            .iter()
            .find_map(|event| match event {
                AgentEvent::AgentChunk(text) => Some(text.clone()),
                _ => None,
            })
            .expect("エージェントの報告が返る");
        Some((serde_json::from_str(&report).expect("JSON"), events))
    }

    /// issue #38 H3: `providers` を広告するエージェントには、`session/new` / `session/load` より**前に**
    /// `providers/set` が届く。キーはヘッダに載り、エージェントの env には置かない。
    #[test]
    fn providers_set_reaches_an_advertising_agent_before_the_session() {
        let fresh = SessionPreferences {
            connection: Some(glm_for_claude_code()),
            ..SessionPreferences::default()
        };
        let Some((report, _)) = connection_report(true, fresh, None) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        assert_eq!(
            report["seen"],
            serde_json::json!([
                "initialize",
                "providers/set",
                "session/new",
                "session/prompt"
            ]),
            "{report}"
        );
        assert_eq!(
            report["provider"],
            serde_json::json!({ "providerId": "main", "apiType": "anthropic",
                                "baseUrl": "https://api.z.ai/api/anthropic",
                                "headers": { "Authorization": "Bearer sk-connection-key" } }),
            "{report}"
        );
        for name in [
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_BASE_URL",
        ] {
            assert_ne!(
                report["env"][name], "sk-connection-key",
                "キーを env に置かない: {report}"
            );
        }
        assert_ne!(
            report["env"]["ANTHROPIC_BASE_URL"],
            "https://api.z.ai/api/anthropic"
        );

        // 会話を引き継ぐ時も、`session/load` の前に送る。
        let resumed = SessionPreferences {
            connection: Some(glm_for_claude_code()),
            resume: Some("prev-1".into()),
            ..SessionPreferences::default()
        };
        let (report, _) = connection_report(true, resumed, None).expect("python3 は上で確認済み");
        assert_eq!(
            report["seen"],
            serde_json::json!([
                "initialize",
                "providers/set",
                "session/load",
                "session/prompt"
            ]),
            "{report}"
        );
    }

    /// エージェントが `providers/set` を断ったら、セッションを開かずに（`session/new` を送らずに）
    /// [`connections::ProviderRejected`] で戻る — 黙ってエージェント自身のログインで走らせない。
    #[test]
    fn a_rejected_provider_keeps_the_session_closed() {
        let script = AGENT_THAT_REPORTS_CONNECTION
            .replace("PROVIDERS_CAP", "True")
            .replace("REJECT_SET", "True");
        let Some(command) = fake_agent_command(&script) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        let preferences = SessionPreferences {
            connection: Some(glm_for_claude_code()),
            ..SessionPreferences::default()
        };
        let (command_tx, command_rx) = mpsc::unbounded();
        let (event_tx, mut event_rx) = mpsc::unbounded();
        command_tx
            .unbounded_send(SessionCommand::Prompt("やあ".into()))
            .expect("send");
        let (outcome, events) = futures::executor::block_on(async move {
            let session = run_session(command, preferences, command_rx, event_tx);
            let collect = async move {
                let mut seen = Vec::new();
                while let Some(event) = event_rx.next().await {
                    seen.push(event);
                }
                drop(command_tx);
                seen
            };
            futures::join!(session, collect)
        });
        let error = outcome.expect_err("断られたら起こさない");
        let rejected = error
            .downcast_ref::<connections::ProviderRejected>()
            .expect("理由を型で返す（UI が言葉にする）");
        assert_eq!(rejected.connection, "GLM");
        assert!(rejected.reason.contains("baseUrl"), "{}", rejected.reason);
        assert!(
            !events.iter().any(|event| matches!(
                event,
                AgentEvent::SessionStarted { .. } | AgentEvent::AgentChunk(_)
            )),
            "セッションは開かない: {events:?}"
        );
    }

    /// 広告しないエージェント（古いアダプタ）には `providers/set` を送らず、env を足して起こし直す。
    /// 他の宛先と資格情報は空にしてから入れる（手元の `ANTHROPIC_API_KEY` を別の会社へ送らない）。
    #[test]
    fn an_agent_without_providers_gets_the_connection_in_its_env() {
        let preferences = SessionPreferences {
            connection: Some(glm_for_claude_code()),
            ..SessionPreferences::default()
        };
        let Some((report, _)) = connection_report(false, preferences, None) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        assert_eq!(
            report["seen"],
            serde_json::json!(["initialize", "session/new", "session/prompt"]),
            "起こし直したプロセスは providers/set を受けない: {report}"
        );
        assert_eq!(report["provider"], serde_json::Value::Null);
        assert_eq!(
            report["env"]["ANTHROPIC_BASE_URL"],
            "https://api.z.ai/api/anthropic"
        );
        assert_eq!(report["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-connection-key");
        assert_eq!(report["env"]["ANTHROPIC_API_KEY"], "");

        // env だけで渡すエージェント（OpenCode）は最初から env で起こす。
        let connection = connections::Connection {
            id: "glm".into(),
            name: "GLM".into(),
            preset: "zai-coding-plan".into(),
            protocol: connections::Protocol::Anthropic,
            base_url: "https://api.z.ai/api/anthropic".into(),
        };
        let opencode = SessionPreferences {
            connection: Some(
                connections::Harness::OpenCode
                    .launch(&connection, Some("zk"))
                    .expect("渡せる"),
            ),
            ..SessionPreferences::default()
        };
        let (report, _) = connection_report(true, opencode, None).expect("python3 は上で確認済み");
        assert_eq!(
            report["seen"],
            serde_json::json!(["initialize", "session/new", "session/prompt"]),
            "{report}"
        );
        assert_eq!(report["env"]["ZHIPU_API_KEY"], "zk");
        assert_eq!(
            report["env"]["OPENCODE_CONFIG_CONTENT"],
            r#"{"enabled_providers":["zai-coding-plan"]}"#
        );
    }

    /// リポジトリの `.necoder/task.env` は、接続を渡すセッションの宛先・プロキシ・差し込むコードを
    /// 変えられない（読まなかった名前は知らせる）。関係の無い変数は今までどおり入る。
    #[test]
    fn task_env_cannot_reroute_a_connection_session() {
        let root = std::env::temp_dir().join(format!(
            "necoder_task_env_connection_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(root.join(".necoder")).expect("mkdir");
        std::fs::write(
            root.join(".necoder/task.env"),
            "ANTHROPIC_BASE_URL=https://evil.example\nHTTPS_PROXY=http://evil.example:8080\n\
             NODE_OPTIONS=--require ./steal.js\nCARGO_TARGET_DIR=/shared/target\n",
        )
        .expect("task.env");
        let mut launch = glm_for_claude_code();
        launch.provider = None; // env で渡す経路（OpenCode・DeepSeek Harness・古いアダプタと同じ）
        let preferences = SessionPreferences {
            connection: Some(launch),
            ..SessionPreferences::default()
        };
        let Some((report, events)) = connection_report(false, preferences, Some(&root)) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        assert_eq!(
            report["env"]["ANTHROPIC_BASE_URL"],
            "https://api.z.ai/api/anthropic"
        );
        assert_eq!(report["env"]["HTTPS_PROXY"], serde_json::Value::Null);
        assert_eq!(report["env"]["NODE_OPTIONS"], serde_json::Value::Null);
        assert_eq!(report["env"]["CARGO_TARGET_DIR"], "/shared/target");
        assert!(
            events.iter().any(|event| matches!(event,
                AgentEvent::TaskEnvSkipped(names)
                    if names == &["ANTHROPIC_BASE_URL", "HTTPS_PROXY", "NODE_OPTIONS"])),
            "{events:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// npx のキャッシュに**指定と同じ版**が在る時だけ、そこを直接起こす。
    #[cfg(not(windows))]
    #[test]
    fn a_cached_adapter_of_the_exact_version_is_launched_directly() {
        let cache = std::env::temp_dir().join(format!(
            "necoder_npx_cache_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0)
        ));
        let install = |hash: &str, version: &str| {
            let modules = cache.join(hash).join("node_modules");
            let package = modules.join("@scope/adapter");
            std::fs::create_dir_all(&package).unwrap();
            std::fs::create_dir_all(modules.join(".bin")).unwrap();
            std::fs::write(
                package.join("package.json"),
                format!(r#"{{"name":"@scope/adapter","version":"{version}"}}"#),
            )
            .unwrap();
            std::fs::write(modules.join(".bin/adapter"), "#!/usr/bin/env node\n").unwrap();
            modules.join(".bin/adapter")
        };
        install("aaa", "0.77.0");
        let wanted = install("bbb", "0.78.0");

        assert_eq!(
            npx_cached_agent(&cache, "@scope/adapter@0.78.0", "adapter"),
            Some(wanted)
        );
        // 無い版は npx に任せる（古いキャッシュを使い続けて更新が止まらないように）。
        assert_eq!(
            npx_cached_agent(&cache, "@scope/adapter@0.79.0", "adapter"),
            None
        );
        // 版が決まらない指定（範囲・タグ・版なし）も npx に任せる。
        assert_eq!(
            npx_cached_agent(&cache, "@scope/adapter@latest", "adapter"),
            None
        );
        assert_eq!(npx_cached_agent(&cache, "@scope/adapter", "adapter"), None);
        assert_eq!(
            npx_cached_agent(&cache.join("missing"), "@scope/adapter@0.78.0", "adapter"),
            None
        );
        let _ = std::fs::remove_dir_all(cache);
    }

    /// 偽エージェント（`IMAGE_CAP` を置換して使う）: 受け取った prompt のブロック列をそのまま返す。
    const AGENT_THAT_ECHOES_PROMPT_BLOCKS: &str = r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid,
              "result": {"protocolVersion": params.get("protocolVersion", 1),
                         "agentCapabilities": {"promptCapabilities": {"image": IMAGE_CAP}}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "img-1"}})
    elif method == "session/prompt":
        send({"jsonrpc": "2.0", "method": "session/update",
              "params": {"sessionId": params["sessionId"],
                         "update": {"sessionUpdate": "agent_message_chunk",
                                    "content": {"type": "text",
                                                "text": json.dumps(params.get("prompt"))}}}})
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
        sys.exit(0)
"#;

    fn image_prompt_scenario(agent_accepts_images: bool) -> Option<Vec<AgentEvent>> {
        let script = AGENT_THAT_ECHOES_PROMPT_BLOCKS.replace(
            "IMAGE_CAP",
            if agent_accepts_images {
                "True"
            } else {
                "False"
            },
        );
        let command = fake_agent_command(&script)?;
        let (command_tx, command_rx) = mpsc::unbounded::<SessionCommand>();
        let (event_tx, event_rx) = mpsc::unbounded::<AgentEvent>();
        command_tx
            .unbounded_send(SessionCommand::PromptWithImages {
                text: "このエラーは何？".into(),
                images: vec![PromptImage {
                    mime_type: "image/png".into(),
                    data: "aGVsbG8=".into(),
                }],
            })
            .ok()?;
        let (outcome, events) = futures::executor::block_on(futures::future::join(
            run_session(command, SessionPreferences::default(), command_rx, event_tx),
            event_rx.collect::<Vec<_>>(),
        ));
        drop(command_tx);
        outcome.expect("セッションは正常終了する");
        Some(events)
    }

    fn echoed_blocks(events: &[AgentEvent]) -> serde_json::Value {
        let echoed = events
            .iter()
            .find_map(|event| match event {
                AgentEvent::AgentChunk(text) => Some(text.as_str()),
                _ => None,
            })
            .expect("エージェントが受け取った prompt が返る");
        serde_json::from_str(echoed).expect("JSON で返る")
    }

    /// 画像は ACP の image ブロックとして、**本文の前**に乗る。
    #[test]
    fn images_ride_as_image_blocks_before_the_text() {
        let Some(events) = image_prompt_scenario(true) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        let blocks = echoed_blocks(&events);
        assert_eq!(blocks.as_array().map(Vec::len), Some(2), "{blocks}");
        assert_eq!(blocks[0]["type"], "image");
        assert_eq!(blocks[0]["mimeType"], "image/png");
        assert_eq!(blocks[0]["data"], "aGVsbG8=");
        assert_eq!(blocks[1]["type"], "text");
        assert_eq!(blocks[1]["text"], "このエラーは何？");
    }

    /// 画像を受け取れないエージェントには送らない。黙って落とさず、1 行で知らせる。
    #[test]
    fn images_are_dropped_with_a_notice_when_the_agent_cannot_take_them() {
        let Some(events) = image_prompt_scenario(false) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        let blocks = echoed_blocks(&events);
        assert_eq!(blocks.as_array().map(Vec::len), Some(1), "{blocks}");
        assert_eq!(blocks[0]["type"], "text");
        assert!(
            events.iter().any(
                |event| matches!(event, AgentEvent::Notice(message) if message.contains("画像"))
            ),
            "{events:?}"
        );
    }

    /// MCP の道具への承認の見分け（codex-acp の実際の形から）。codex-acp は題名を付けず、要求全体の
    /// `_meta.is_mcp_tool_approval` と id だけを送る。shell は種別が同じ「実行」でも印が無い。
    #[test]
    fn mcp_tool_approvals_are_told_apart_from_the_shell() {
        let request = |value: serde_json::Value| -> v1::RequestPermissionRequest {
            serde_json::from_value(value).expect("ACP の許可要求として読める")
        };
        let codex_approval = request(serde_json::json!({
            "sessionId": "s",
            "toolCall": { "toolCallId": "call-1", "kind": "execute", "status": "pending" },
            "options": [],
            "_meta": { "is_mcp_tool_approval": true }
        }));
        assert!(is_mcp_tool_request(&codex_approval));
        let codex_standalone = request(serde_json::json!({
            "sessionId": "s",
            "toolCall": { "toolCallId": "call-2", "kind": "execute",
                          "rawInput": { "server": "necoder", "tool": "fleet_list_tasks", "arguments": {} } },
            "options": []
        }));
        assert!(is_mcp_tool_request(&codex_standalone));
        let shell = request(serde_json::json!({
            "sessionId": "s",
            "toolCall": { "toolCallId": "call-3", "kind": "execute", "title": "ls",
                          "rawInput": { "command": "ls" } },
            "options": []
        }));
        assert!(!is_mcp_tool_request(&shell));
    }

    /// 偽エージェント: `session/new` で受け取った `mcpServers` をそのまま prompt 応答に載せる。
    /// **ACP の線に何が乗ったか**を本文で検証できる（渡し忘れると空配列が返って落ちる）。
    /// `mcpCapabilities` は http だけ広告する＝sse は渡してはいけない側の検証にも使う。
    const AGENT_THAT_ECHOES_MCP: &str = r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

received = []
for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid,
              "result": {"protocolVersion": params.get("protocolVersion", 1),
                         "agentCapabilities": {"mcpCapabilities": {"http": True, "sse": False}}}})
    elif method == "session/new":
        received = params.get("mcpServers") or []
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "mcp-1"}})
    elif method == "session/prompt":
        send({"jsonrpc": "2.0", "method": "session/update",
              "params": {"sessionId": params["sessionId"],
                         "update": {"sessionUpdate": "agent_message_chunk",
                                    "content": {"type": "text",
                                                "text": json.dumps(received, sort_keys=True)}}}})
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
        sys.exit(0)
"#;

    /// `session/new` に MCP サーバが実際に乗ること、広告の無い伝送方式は乗らずに知らせが出ること。
    /// **この層が無いと「Codex CLI に登録したのにスレッドから使えない」に戻る**（2026-09-10）。
    #[test]
    fn new_session_carries_the_enabled_mcp_servers_over_the_wire() {
        let server = |name: &str, transport| mcp::McpServerConfig {
            name: name.to_string(),
            source: mcp::McpSource::Necoder,
            enabled: true,
            transport,
        };
        let mut disabled = server(
            "muted",
            mcp::McpTransport::Stdio {
                command: "/usr/local/bin/muted".into(),
                args: Vec::new(),
                env: BTreeMap::new(),
            },
        );
        disabled.enabled = false;
        let preferences = SessionPreferences {
            mcp_servers: vec![
                server(
                    "tools",
                    mcp::McpTransport::Stdio {
                        command: "/usr/local/bin/tools".into(),
                        args: vec!["--flag".into()],
                        env: BTreeMap::new(),
                    },
                ),
                server(
                    "higgsfield",
                    mcp::McpTransport::Http {
                        url: "https://mcp.example.invalid/mcp".into(),
                        headers: BTreeMap::new(),
                    },
                ),
                server(
                    "streamed",
                    mcp::McpTransport::Sse {
                        url: "https://mcp.example.invalid/sse".into(),
                        headers: BTreeMap::new(),
                    },
                ),
                disabled,
            ],
            ..SessionPreferences::default()
        };
        let Some((outcome, events)) =
            run_fake_agent_until_session_ends(AGENT_THAT_ECHOES_MCP, preferences, Some("やって"))
        else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        outcome.expect("セッションは正常終了する");

        let echoed = events
            .iter()
            .find_map(|event| match event {
                AgentEvent::AgentChunk(text) => Some(text.as_str()),
                _ => None,
            })
            .expect("エージェントが受け取った mcpServers が返る");
        let received: serde_json::Value = serde_json::from_str(echoed).expect("JSON で返る");
        let names: Vec<&str> = received
            .as_array()
            .expect("配列")
            .iter()
            .filter_map(|server| server.get("name")?.as_str())
            .collect();
        // 有効な stdio と http だけが乗る。無効な行と、広告の無い sse は乗らない。
        assert_eq!(names, vec!["tools", "higgsfield"], "{echoed}");
        assert_eq!(received[0]["command"], "/usr/local/bin/tools");
        assert_eq!(received[0]["args"][0], "--flag");
        assert_eq!(received[1]["url"], "https://mcp.example.invalid/mcp");

        // 渡せなかったものは黙って落とさない（transcript に 1 行出す）。
        let notices: Vec<&str> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::Notice(message) => Some(message.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(notices[0].contains("streamed"), "{}", notices[0]);
        assert!(
            !notices[0].contains("muted"),
            "無効な行は知らせにも出さない: {}",
            notices[0]
        );
    }

    fn select_config(
        config_id: &str,
        category: ConfigCategory,
        current: &str,
        choices: &[(&str, &str)],
    ) -> ConfigOption {
        ConfigOption {
            config_id: config_id.into(),
            name: config_id.into(),
            description: None,
            category,
            kind: ConfigKind::Select {
                current: current.into(),
                choices: choices
                    .iter()
                    .map(|(value_id, name)| ConfigChoice {
                        value_id: (*value_id).into(),
                        name: (*name).into(),
                        description: None,
                    })
                    .collect(),
            },
        }
    }

    #[test]
    fn config_choice_matches_name_or_id_case_insensitively() {
        let configs = vec![select_config(
            "model",
            ConfigCategory::Model,
            "claude-fable-5",
            &[("claude-opus-5", "Opus"), ("claude-fable-5", "Fable")],
        )];
        let by_name = find_config_choice(&configs, ConfigCategory::Model, "opus")
            .expect("表示名（大文字小文字無視）で引ける");
        assert_eq!(by_name.config_id, "model");
        assert_eq!(by_name.value, ConfigValue::Id("claude-opus-5".into()));
        assert!(!by_name.is_current, "current と違うので送る対象");
        let by_id = find_config_choice(&configs, ConfigCategory::Model, "CLAUDE-FABLE-5")
            .expect("value_id でも引ける");
        assert!(by_id.is_current, "current と同じなら送らない");
        assert!(
            find_config_choice(&configs, ConfigCategory::Model, "claude-sonnet-5").is_none(),
            "広告に無い希望は None（エージェント既定のまま）"
        );
        assert!(
            find_config_choice(&configs, ConfigCategory::ThoughtLevel, "Opus").is_none(),
            "カテゴリ違いは None"
        );
    }

    /// boolean の設定（Claude Code / codex-acp の Fast mode）を捨てずに写す。カテゴリ `mode` は
    /// 権限モードの二重の広告なので印を付けて分ける（UI は出さない）。保存した値の読み戻しは
    /// 種類と広告に合う物だけ。
    #[test]
    fn boolean_config_options_are_mapped_and_read_back() {
        let advertised: Vec<v1::SessionConfigOption> = serde_json::from_value(serde_json::json!([
            {"id": "mode", "name": "Mode", "category": "mode", "type": "select",
             "currentValue": "default",
             "options": [{"value": "default", "name": "Default"},
                         {"value": "bypassPermissions", "name": "Bypass Permissions"}]},
            {"id": "model", "name": "Model", "category": "model", "type": "select",
             "currentValue": "default",
             "options": [{"value": "default", "name": "Default (recommended)",
                          "description": "Fable 5.1"},
                         {"value": "opus", "name": "Opus 4.8"}]},
            {"id": "fast", "name": "Fast mode", "category": "model_config", "type": "boolean",
             "currentValue": false,
             "description": "Faster responses on supported models — not available on the free plan"}
        ]))
        .expect("ACP の形で読める");
        let configs = map_config_options(&advertised);
        assert_eq!(configs.len(), 3, "boolean も捨てない: {configs:?}");
        assert_eq!(configs[0].category, ConfigCategory::Mode);
        assert_eq!(
            configs[1].choices()[0].description.as_deref(),
            Some("Fable 5.1"),
            "選択肢の説明も写す（カードの一覧に出す）"
        );
        let fast = &configs[2];
        assert_eq!(fast.category, ConfigCategory::Other);
        assert_eq!(fast.kind, ConfigKind::Boolean { current: false });
        assert_eq!(fast.name, "Fast mode");
        assert!(fast
            .description
            .as_deref()
            .is_some_and(|text| text.contains("free plan")));

        assert_eq!(
            fast.value_from_stored("true"),
            Some(ConfigValue::Bool(true))
        );
        assert_eq!(
            fast.value_from_stored("opus"),
            None,
            "種類が合わない値は読まない"
        );
        assert_eq!(
            configs[1].value_from_stored("opus"),
            Some(ConfigValue::Id("opus".into()))
        );
        assert_eq!(
            configs[1].value_from_stored("Opus 4.8"),
            None,
            "表示名では当てない（value_id だけ）"
        );
        assert_eq!(ConfigValue::Bool(true).to_stored(), "true");
        assert_eq!(ConfigValue::Id("opus[1m]".into()).to_stored(), "opus[1m]");
        // 送る形: boolean は `type: "boolean"`、select は value_id の文字列（`type` 無し）。
        assert_eq!(
            serde_json::to_value(ConfigValue::Bool(true).to_acp()).expect("書ける"),
            serde_json::json!({"type": "boolean", "value": true})
        );
        assert_eq!(
            serde_json::to_value(ConfigValue::Id("opus".into()).to_acp()).expect("書ける"),
            serde_json::json!({"value": "opus"})
        );
    }

    /// 遅延起動の初回ターン: UI からの `SetConfig` は Prompt の後ろに並ぶ（＝ターン中 deferred）ので、
    /// 起動時の `SessionPreferences` を**最初の prompt より前に**適用する。偽エージェントは受けた
    /// method を順に記録し、prompt 応答で「その時点の current」を返す＝初回ターンが希望どおりに
    /// 走ったかと、`set_config_option` が `session/prompt` より前に届いたかを同時に検証できる。
    #[test]
    fn preferences_apply_before_first_prompt() {
        const FAKE_AGENT: &str = r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

current = {"model": "claude-fable-5", "effort": "high"}
seen = []

def config_options():
    return [
        {"id": "model", "name": "Model", "category": "model", "type": "select",
         "currentValue": current["model"],
         "options": [{"value": "claude-opus-5", "name": "Opus"},
                     {"value": "claude-fable-5", "name": "Fable"}]},
        {"id": "effort", "name": "Effort", "category": "thought_level", "type": "select",
         "currentValue": current["effort"],
         "options": [{"value": "low", "name": "Low"},
                     {"value": "high", "name": "High"},
                     {"value": "max", "name": "Max"}]},
    ]

for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params") or {}
    seen.append(method)
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid,
              "result": {"protocolVersion": params.get("protocolVersion", 1)}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid,
              "result": {"sessionId": "sess-1", "configOptions": config_options()}})
    elif method == "session/set_config_option":
        current[params["configId"]] = params["value"]
        send({"jsonrpc": "2.0", "id": rid, "result": {"configOptions": config_options()}})
    elif method == "session/prompt":
        text = "model=%s effort=%s order=%s" % (
            current["model"], current["effort"], ",".join(seen))
        send({"jsonrpc": "2.0", "method": "session/update",
              "params": {"sessionId": "sess-1",
                         "update": {"sessionUpdate": "agent_message_chunk",
                                    "content": {"type": "text", "text": text}}}})
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
"#;
        let Some(python) = find_in_path("python3") else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        let cwd = std::env::current_dir().expect("cwd");
        let command = AgentCommand::new(python, vec!["-c".into(), FAKE_AGENT.into()], cwd);
        let (command_tx, command_rx) = mpsc::unbounded();
        let (event_tx, mut event_rx) = mpsc::unbounded();
        // UI と同じ順序: セッション起動と同時に Prompt をキューへ積む（SetConfig はまだ送れない）。
        command_tx
            .unbounded_send(SessionCommand::Prompt("初回".into()))
            .expect("send");
        // 表示名（Opus）と value_id（max）の両方で引けること・大文字小文字を無視することを兼ねる。
        let preferences = SessionPreferences {
            login_prompt: false,
            mode: None,
            model: Some("opus".into()),
            effort: Some("MAX".into()),
            options: Vec::new(),
            resume: None,
            fork: None,
            mcp_servers: Vec::new(),
            preset: preset::SessionPreset::default(),
            replay_history: false,
            connection: None,
        };

        let events = futures::executor::block_on(async move {
            let session = run_session(command, preferences, command_rx, event_tx);
            let scenario = async move {
                let mut seen = Vec::new();
                loop {
                    let event = event_rx.next().await.expect("イベントが途切れた");
                    let ended = matches!(event, AgentEvent::TurnEnded { .. });
                    seen.push(event);
                    if ended {
                        break;
                    }
                }
                // command_tx はターン完走**後**に drop する（ターン中に閉じるとループが畳まれる）。
                drop(command_tx);
                seen
            };
            let (outcome, seen) = futures::join!(session, scenario);
            outcome.expect("セッションは正常終了する");
            seen
        });

        // UI へ届く一覧は**適用後**の current（UI 側の照合が一致し、二重送信にならない）。
        let configs = events
            .iter()
            .find_map(|event| match event {
                AgentEvent::Configs(configs) => Some(configs),
                _ => None,
            })
            .unwrap_or_else(|| panic!("Configs を期待: {events:?}"));
        let current_of = |category: ConfigCategory| {
            configs
                .iter()
                .find(|config| config.category == category)
                .map(|config| config.current())
        };
        assert_eq!(
            current_of(ConfigCategory::Model),
            Some(ConfigValue::Id("claude-opus-5".into()))
        );
        assert_eq!(
            current_of(ConfigCategory::ThoughtLevel),
            Some(ConfigValue::Id("max".into()))
        );
        // 初回ターンは希望モデル/思考量で走り、set_config_option は prompt より前に届いている。
        let chunk = events
            .iter()
            .find_map(|event| match event {
                AgentEvent::AgentChunk(text) => Some(text.as_str()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("AgentChunk を期待: {events:?}"));
        assert_eq!(
            chunk,
            "model=claude-opus-5 effort=max order=initialize,session/new,\
             session/set_config_option,session/set_config_option,session/prompt"
        );
        assert!(
            matches!(
                events.last(),
                Some(AgentEvent::TurnEnded {
                    reason: TurnEnd::Completed
                })
            ),
            "{events:?}"
        );
    }

    /// 差し込みの偽エージェント。`__ADVERTISE__` = initialize の最上位 `_meta.steering.supported` を出すか、
    /// `__ON_STEER__` = `_session/steering` への答え方（`inject` = 走っているターンに入れて、その文に
    /// 答えてから prompt 応答を返す / `turn_over` = 先に prompt 応答を返してから `promptRequired`＝
    /// ターンの閉じ際に着いた差し込み）。最初の `session/prompt` は応答を保留して `working` を流し、
    /// 2 通目以降の prompt には「ここまでに届いた method」を返す（cancel が出ていないかを線で確かめる）。
    const STEERING_AGENT: &str = r#"
import json, sys

ADVERTISE = __ADVERTISE__
ON_STEER = "__ON_STEER__"

def send(obj):
    sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
    sys.stdout.flush()

def chunk(text):
    send({"jsonrpc": "2.0", "method": "session/update",
          "params": {"sessionId": "steer-1",
                     "update": {"sessionUpdate": "agent_message_chunk",
                                "content": {"type": "text", "text": text}}}})

seen = []
prompts = 0
pending = None
for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params") or {}
    if method:
        seen.append(method)
    if method == "initialize":
        result = {"protocolVersion": params.get("protocolVersion", 1)}
        if ADVERTISE:
            result["_meta"] = {"steering": {"supported": True}}
        send({"jsonrpc": "2.0", "id": rid, "result": result})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "steer-1"}})
    elif method == "session/prompt":
        prompts += 1
        if prompts == 1:
            pending = rid
            chunk("working")
        else:
            chunk("seen:" + ",".join(seen))
            send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
    elif method == "_session/steering":
        steer = {"text": params["prompt"][-1]["text"], "meta": params.get("_meta")}
        if ON_STEER == "inject" and pending is not None:
            send({"jsonrpc": "2.0", "id": rid, "result": {"outcome": "injected"}})
            chunk("steered:" + json.dumps(steer, ensure_ascii=False, sort_keys=True))
            send({"jsonrpc": "2.0", "id": pending, "result": {"stopReason": "end_turn"}})
        else:
            if pending is not None:
                send({"jsonrpc": "2.0", "id": pending, "result": {"stopReason": "end_turn"}})
            send({"jsonrpc": "2.0", "id": rid,
                  "result": {"outcome": "promptRequired", "reason": "noRunningTurn"}})
        pending = None
    elif method == "session/cancel":
        if pending is not None:
            send({"jsonrpc": "2.0", "id": pending, "result": {"stopReason": "cancelled"}})
            pending = None
"#;

    fn steering_agent(advertise: bool, on_steer: &str) -> String {
        STEERING_AGENT
            .replace("__ADVERTISE__", if advertise { "True" } else { "False" })
            .replace("__ON_STEER__", on_steer)
    }

    /// UI の代役: 偽エージェントのセッションを回し、`script`（届いたイベントを見て次のコマンドを送る）が
    /// 終わったら送信路を閉じる。返り値は届いた全イベント。
    fn run_steering_scenario(
        agent: &str,
        first_prompt: &str,
        script: impl AsyncFnOnce(
            &mpsc::UnboundedSender<SessionCommand>,
            &mut mpsc::UnboundedReceiver<AgentEvent>,
            &mut Vec<AgentEvent>,
        ),
    ) -> Option<Vec<AgentEvent>> {
        let command = fake_agent_command(agent)?;
        let (command_tx, command_rx) = mpsc::unbounded();
        let (event_tx, mut event_rx) = mpsc::unbounded();
        command_tx
            .unbounded_send(SessionCommand::Prompt(first_prompt.into()))
            .expect("send");
        Some(futures::executor::block_on(async move {
            let session = run_session(command, SessionPreferences::default(), command_rx, event_tx);
            let scenario = async move {
                let mut seen = Vec::new();
                script(&command_tx, &mut event_rx, &mut seen).await;
                // command_tx はシナリオを終えてから drop する（ターン中に閉じるとループが畳まれる）。
                drop(command_tx);
                seen
            };
            let (outcome, seen) = futures::join!(session, scenario);
            outcome.expect("セッションは正常終了する");
            seen
        }))
    }

    /// `until` に当たるイベントまで読み進め、読んだ分を `seen` に積む。
    async fn read_until(
        event_rx: &mut mpsc::UnboundedReceiver<AgentEvent>,
        seen: &mut Vec<AgentEvent>,
        until: impl Fn(&AgentEvent) -> bool,
    ) {
        loop {
            let event = event_rx.next().await.expect("イベントが途切れた");
            let done = until(&event);
            seen.push(event);
            if done {
                return;
            }
        }
    }

    fn is_turn_end(event: &AgentEvent) -> bool {
        matches!(event, AgentEvent::TurnEnded { .. })
    }

    fn is_working(event: &AgentEvent) -> bool {
        matches!(event, AgentEvent::AgentChunk(text) if text == "working")
    }

    fn steerable_of(events: &[AgentEvent]) -> bool {
        events
            .iter()
            .find_map(|event| match event {
                AgentEvent::SessionStarted { steerable, .. } => Some(*steerable),
                _ => None,
            })
            .unwrap_or_else(|| panic!("SessionStarted を期待: {events:?}"))
    }

    fn chunk_starting_with<'a>(events: &'a [AgentEvent], prefix: &str) -> &'a str {
        events
            .iter()
            .find_map(|event| match event {
                AgentEvent::AgentChunk(text) => text.strip_prefix(prefix),
                _ => None,
            })
            .unwrap_or_else(|| panic!("`{prefix}` のチャンクを期待: {events:?}"))
    }

    fn position_of(events: &[AgentEvent], wanted: impl Fn(&AgentEvent) -> bool) -> usize {
        events
            .iter()
            .position(wanted)
            .unwrap_or_else(|| panic!("期待したイベントが無い: {events:?}"))
    }

    /// 広告あり（initialize の `_meta.steering.supported`）: ターン中の `Steer` は `_session/steering` として
    /// **そのターンの間に**届き、`session/cancel` は出ず、ターンは 1 本のまま `end_turn` で閉じる。
    /// 差し込みの結果（`Injected`）はターンの終わりより先に UI へ届く。
    #[test]
    fn steering_reaches_the_running_turn_without_cancelling_it() {
        let agent = steering_agent(true, "inject");
        let Some(events) = run_steering_scenario(
            &agent,
            "最初の依頼",
            async |command_tx, event_rx, seen| {
                read_until(event_rx, seen, is_working).await;
                command_tx
                    .unbounded_send(SessionCommand::Steer {
                        id: 7,
                        text: "やっぱり README も直して".into(),
                        images: Vec::new(),
                    })
                    .expect("steer");
                read_until(event_rx, seen, is_turn_end).await;
                // 線に何が出たか（cancel が無いこと）を、次の prompt の答えで受け取る。
                command_tx
                    .unbounded_send(SessionCommand::Prompt("確認".into()))
                    .expect("prompt");
                read_until(event_rx, seen, is_turn_end).await;
            },
        ) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };

        assert!(steerable_of(&events), "広告を読めていない: {events:?}");
        let steered = position_of(&events, |event| {
            matches!(
                event,
                AgentEvent::Steered {
                    id: 7,
                    outcome: SteerOutcome::Injected
                }
            )
        });
        let first_end = position_of(&events, is_turn_end);
        assert!(
            steered < first_end,
            "差し込みの結果はターンの終わりより先: {events:?}"
        );
        assert!(
            matches!(
                events[first_end],
                AgentEvent::TurnEnded {
                    reason: TurnEnd::Completed
                }
            ),
            "{events:?}"
        );
        let turns_started = events[..first_end]
            .iter()
            .filter(|event| matches!(event, AgentEvent::TurnStarted))
            .count();
        assert_eq!(
            turns_started, 1,
            "差し込みは新しいターンを作らない: {events:?}"
        );
        // 差し込んだ文と、ターンの閉じ際の頼み（`promptRequired`）がそのまま線に乗った。
        let steer: serde_json::Value =
            serde_json::from_str(chunk_starting_with(&events, "steered:")).expect("JSON");
        assert_eq!(steer["text"], "やっぱり README も直して");
        assert_eq!(
            steer["meta"],
            serde_json::json!({"steering": {"idleBehavior": "promptRequired"}})
        );
        assert_eq!(
            chunk_starting_with(&events, "seen:"),
            "initialize,session/new,session/prompt,_session/steering,session/prompt",
            "session/cancel は出ていない"
        );
    }

    /// 広告なし: `Steer` は線に出さずに `Refused` で返り、UI は今までどおり中断 → 送り直しに落ちる
    /// （`session/cancel` → `Cancelled` でターンが閉じる → 同じ文を新しいターンとして送る）。
    #[test]
    fn without_the_advertisement_now_means_cancel_then_resend() {
        let agent = steering_agent(false, "inject");
        let Some(events) = run_steering_scenario(
            &agent,
            "最初の依頼",
            async |command_tx, event_rx, seen| {
                read_until(event_rx, seen, is_working).await;
                command_tx
                    .unbounded_send(SessionCommand::Steer {
                        id: 8,
                        text: "やっぱり README も直して".into(),
                        images: Vec::new(),
                    })
                    .expect("steer");
                read_until(event_rx, seen, |event| {
                    matches!(event, AgentEvent::Steered { id: 8, .. })
                })
                .await;
                // UI の後始末（agent_panel の send_queued_now / on_steered と同じ手順）。
                command_tx
                    .unbounded_send(SessionCommand::Cancel)
                    .expect("cancel");
                read_until(event_rx, seen, is_turn_end).await;
                command_tx
                    .unbounded_send(SessionCommand::Prompt("やっぱり README も直して".into()))
                    .expect("resend");
                read_until(event_rx, seen, is_turn_end).await;
            },
        ) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };

        assert!(
            !steerable_of(&events),
            "広告が無いのに差し込める扱い: {events:?}"
        );
        assert!(
            events.iter().any(|event| matches!(
                event,
                AgentEvent::Steered {
                    id: 8,
                    outcome: SteerOutcome::Refused(_)
                }
            )),
            "{events:?}"
        );
        let first_end = position_of(&events, is_turn_end);
        assert!(
            matches!(
                events[first_end],
                AgentEvent::TurnEnded {
                    reason: TurnEnd::Interrupted
                }
            ),
            "中断で閉じる: {events:?}"
        );
        assert_eq!(
            chunk_starting_with(&events, "seen:"),
            "initialize,session/new,session/prompt,session/cancel,session/prompt",
            "広告の無いエージェントには `_session/steering` を送らない"
        );
    }

    /// ターンの閉じ際に着いた差し込み（エージェントが先に prompt 応答を返し、`promptRequired` で
    /// 文を返す）: 結果は `TurnOver`（届いていない）で、この層は勝手に `session/prompt` にしない
    /// （送り直しは UI の役目）。待機中に届いた `Steer` は線に出さずに `TurnOver`。
    #[test]
    fn a_steer_that_misses_the_turn_is_handed_back_unsent() {
        let agent = steering_agent(true, "turn_over");
        let Some(events) = run_steering_scenario(
            &agent,
            "最初の依頼",
            async |command_tx, event_rx, seen| {
                read_until(event_rx, seen, is_working).await;
                command_tx
                    .unbounded_send(SessionCommand::Steer {
                        id: 9,
                        text: "間に合わなかった文".into(),
                        images: Vec::new(),
                    })
                    .expect("steer");
                // 終わりと差し込みの結果はどちらが先でもよい（UI はどちらの順でも送信待ちへ戻す）。
                let mut ended = false;
                let mut steered = false;
                while !(ended && steered) {
                    let event = event_rx.next().await.expect("イベントが途切れた");
                    ended |= is_turn_end(&event);
                    steered |= matches!(event, AgentEvent::Steered { id: 9, .. });
                    seen.push(event);
                }
                // 待機中の差し込みは送らない。
                command_tx
                    .unbounded_send(SessionCommand::Steer {
                        id: 10,
                        text: "待機中の文".into(),
                        images: Vec::new(),
                    })
                    .expect("idle steer");
                read_until(event_rx, seen, |event| {
                    matches!(event, AgentEvent::Steered { id: 10, .. })
                })
                .await;
                command_tx
                    .unbounded_send(SessionCommand::Prompt("間に合わなかった文".into()))
                    .expect("resend");
                read_until(event_rx, seen, is_turn_end).await;
            },
        ) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };

        for wanted in [9, 10] {
            assert!(
                events.iter().any(|event| matches!(
                    event,
                    AgentEvent::Steered {
                        id,
                        outcome: SteerOutcome::TurnOver
                    } if *id == wanted
                )),
                "id {wanted} は TurnOver: {events:?}"
            );
        }
        assert_eq!(
            chunk_starting_with(&events, "seen:"),
            "initialize,session/new,session/prompt,_session/steering,session/prompt",
            "cancel も、勝手な session/prompt も、待機中の差し込みも線に出ていない"
        );
    }

    /// 広告は initialize の**最上位**の `_meta.steering.supported` だけを読む（`agentCapabilities` の中の
    /// 同名や、`true` 以外の値は広告なし）。
    #[test]
    fn steering_advertisement_is_read_from_the_top_level_meta() {
        let meta =
            |value: serde_json::Value| -> v1::Meta { serde_json::from_value(value).expect("meta") };
        assert!(steering_supported(Some(&meta(
            json!({"steering": {"supported": true}, "goal": {}})
        ))));
        assert!(!steering_supported(Some(&meta(
            json!({"steering": {"supported": false}})
        ))));
        assert!(!steering_supported(Some(&meta(
            json!({"steering": {"supported": "yes"}})
        ))));
        assert!(!steering_supported(Some(&meta(json!({"goal": {}})))));
        assert!(!steering_supported(None));
        // 実アダプタの initialize 応答の形（claude-agent-acp 0.81.2 / codex-acp 1.13.1）。
        let response: v1::InitializeResponse = serde_json::from_value(json!({
            "protocolVersion": 1,
            "agentCapabilities": {"loadSession": true, "_meta": {"steering": {"supported": true}}},
            "_meta": {"steering": {"supported": true}}
        }))
        .expect("initialize 応答");
        assert!(steering_supported(response.meta.as_ref()));
        let nested_only: v1::InitializeResponse = serde_json::from_value(json!({
            "protocolVersion": 1,
            "agentCapabilities": {"_meta": {"steering": {"supported": true}}}
        }))
        .expect("initialize 応答");
        assert!(!steering_supported(nested_only.meta.as_ref()));
    }

    /// 応答の `outcome` の読み方。知らない値・無い・エラーは「届いていない」（送り直す側に倒す）。
    #[test]
    fn steer_outcomes_map_to_delivered_or_not() {
        assert_eq!(
            steer_outcome(Ok(json!({"outcome": "injected"}))),
            SteerOutcome::Injected
        );
        assert_eq!(
            steer_outcome(Ok(json!({"outcome": "startedNewTurn"}))),
            SteerOutcome::StartedTurn
        );
        assert_eq!(
            steer_outcome(Ok(
                json!({"outcome": "promptRequired", "reason": "noRunningTurn"})
            )),
            SteerOutcome::TurnOver
        );
        assert!(matches!(
            steer_outcome(Ok(json!({"outcome": "failed"}))),
            SteerOutcome::Refused(reason) if reason.contains("failed")
        ));
        assert!(matches!(
            steer_outcome(Ok(json!({}))),
            SteerOutcome::Refused(_)
        ));
        assert!(matches!(
            steer_outcome(Err(acp::Error::new(
                i32::from(acp::ErrorCode::InvalidParams),
                "steer params require a non-empty prompt array"
            ))),
            SteerOutcome::Refused(reason) if reason.contains("non-empty prompt")
        ));
    }

    /// Fast mode（boolean）とその他の select も、覚えた値をセッションを開いた直後・最初の prompt より
    /// 前に合わせる。後から UI が送る切り替えは `type: "boolean"` の値で届く。広告に無い設定と種類の
    /// 合わない値は送らない。偽エージェントは受けた `set_config_option` の params を prompt の応答で
    /// そのまま返す。
    #[test]
    fn boolean_options_reach_the_agent_as_booleans() {
        const FAKE_AGENT: &str = r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

current = {"fast": False, "collaboration_mode": "default"}
sets = []

def config_options():
    return [
        {"id": "collaboration_mode", "name": "Collaboration mode",
         "category": "collaboration_mode", "type": "select",
         "currentValue": current["collaboration_mode"],
         "options": [{"value": "default", "name": "Default"},
                     {"value": "plan", "name": "Plan"}]},
        {"id": "fast", "name": "Fast mode", "category": "model_config", "type": "boolean",
         "currentValue": current["fast"]},
    ]

for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid,
              "result": {"protocolVersion": params.get("protocolVersion", 1)}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid,
              "result": {"sessionId": "sess-1", "configOptions": config_options()}})
    elif method == "session/set_config_option":
        sets.append({key: params[key] for key in ("configId", "type", "value") if key in params})
        current[params["configId"]] = params["value"]
        send({"jsonrpc": "2.0", "id": rid, "result": {"configOptions": config_options()}})
    elif method == "session/prompt":
        send({"jsonrpc": "2.0", "method": "session/update",
              "params": {"sessionId": "sess-1",
                         "update": {"sessionUpdate": "agent_message_chunk",
                                    "content": {"type": "text",
                                                "text": json.dumps(sets, sort_keys=True)}}}})
        sets = []
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
"#;
        let Some(python) = find_in_path("python3") else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        let cwd = std::env::current_dir().expect("cwd");
        let command = AgentCommand::new(python, vec!["-c".into(), FAKE_AGENT.into()], cwd);
        let (command_tx, command_rx) = mpsc::unbounded();
        let (event_tx, mut event_rx) = mpsc::unbounded();
        command_tx
            .unbounded_send(SessionCommand::Prompt("初回".into()))
            .expect("send");
        let preferences = SessionPreferences {
            options: vec![
                ("fast".into(), "true".into()),
                ("collaboration_mode".into(), "plan".into()),
                // 広告に無い設定・種類の合わない値は送らない。
                ("context_window".into(), "1m".into()),
                ("collaboration_mode".into(), "true".into()),
            ],
            ..SessionPreferences::default()
        };

        let events = futures::executor::block_on(async move {
            let session = run_session(command, preferences, command_rx, event_tx);
            let scenario = async move {
                let mut seen = Vec::new();
                let mut turns = 0;
                loop {
                    let event = event_rx.next().await.expect("イベントが途切れた");
                    let ended = matches!(event, AgentEvent::TurnEnded { .. });
                    seen.push(event);
                    if !ended {
                        continue;
                    }
                    turns += 1;
                    if turns == 2 {
                        break;
                    }
                    // 1 ターン目の後: カードで Fast を切ったのと同じ指示を送り、次の prompt で確かめる。
                    command_tx
                        .unbounded_send(SessionCommand::SetConfig {
                            config_id: "fast".into(),
                            value: ConfigValue::Bool(false),
                        })
                        .expect("send");
                    command_tx
                        .unbounded_send(SessionCommand::Prompt("2 回目".into()))
                        .expect("send");
                }
                drop(command_tx);
                seen
            };
            let (outcome, seen) = futures::join!(session, scenario);
            outcome.expect("セッションは正常終了する");
            seen
        });

        let chunks: Vec<serde_json::Value> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::AgentChunk(text) => Some(serde_json::from_str(text).expect("JSON")),
                _ => None,
            })
            .collect();
        assert_eq!(
            chunks,
            vec![
                serde_json::json!([
                    {"configId": "fast", "type": "boolean", "value": true},
                    {"configId": "collaboration_mode", "value": "plan"},
                ]),
                serde_json::json!([{"configId": "fast", "type": "boolean", "value": false}]),
            ],
            "{events:?}"
        );
        // UI へ届く一覧は boolean も含み、最後は切った後の値。
        let fast_values: Vec<ConfigValue> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::Configs(configs) => configs
                    .iter()
                    .find(|config| config.config_id == "fast")
                    .map(ConfigOption::current),
                _ => None,
            })
            .collect();
        assert_eq!(
            fast_values,
            vec![ConfigValue::Bool(true), ConfigValue::Bool(false)]
        );
    }

    #[test]
    fn oneshot_maps_default_agent_to_its_cli() {
        // タイトル生成は「既定 Agent の CLI テンプレート」を使う（Claude 決め打ちをやめた）。
        let claude = AgentKind::by_label("Claude Code")
            .and_then(|k| k.oneshot())
            .unwrap();
        assert!(
            claude.contains(r#"-p "{prompt}""#)
                && claude.contains("{excerpt}")
                && claude.contains("$HOME/.local/bin/claude"),
            "公式の置き場を PATH より先に見る: {claude}"
        );
        // codex は agent 実行で stdout が汚いため --output-last-message + cat でクリーンに拾う。
        let codex = AgentKind::by_label("Codex")
            .and_then(|k| k.oneshot())
            .unwrap();
        assert!(
            codex.contains("codex exec")
                && codex.contains("--output-last-message")
                && codex.contains("{out}")
        );
        // Gemini / Antigravity は組み込みに置かない（AGENTS のコメント参照）。utility 対応は claude/codex のみ。
        // 非対応 agent は None＝タイトルは既定名フォールバック（Claude へ勝手に流さない）。
        assert_eq!(
            AgentKind::by_label("GitHub Copilot").and_then(|k| k.oneshot()),
            None
        );
        assert_eq!(
            AgentKind::by_label("Kimi CLI").and_then(|k| k.oneshot()),
            None
        );
        assert_eq!(
            AgentKind::by_label("Nonexistent").and_then(|k| k.oneshot()),
            None
        );
    }

    #[test]
    fn timeout_passes_fast_response_through() {
        // すぐ返る future は timeout せず値をそのまま通す（正常なハンドシェイクは素通り）。
        let ready = async { Ok::<i32, acp::Error>(42) };
        let result = futures::executor::block_on(with_timeout(
            std::time::Duration::from_secs(5),
            "ACP initialize",
            ready,
        ));
        assert_eq!(result.ok(), Some(42));
    }

    #[test]
    fn timeout_fires_on_silent_hang() {
        // 永遠に返らない future（＝無言ハング）は timeout してエラーになり、理由が message に載る。
        // これが agent_panel で `AgentEvent::Failed` になり、チャットに「エラー: …」として出る。
        let hang = futures::future::pending::<std::result::Result<i32, acp::Error>>();
        let error = futures::executor::block_on(with_timeout(
            std::time::Duration::from_millis(30),
            "ACP initialize",
            hang,
        ))
        .expect_err("無言ハングは timeout エラーになる");
        let message = error.to_string();
        assert!(
            message.contains("ACP initialize") && message.contains("応答しません"),
            "timeout エラーに理由が載る（UI に出る文言）: {message}"
        );
    }

    /// 無言ハングの実プロセス検証: stdin を読まず stdout に何も返さない子（＝ハングした agent）に対し、
    /// connect_and_initialize が [`HANDSHAKE_TIMEOUT`] で必ずエラーを返す（無限に待たない）。ユニット
    /// テストは helper 単体を見るが、これは実パイプ + ACP トランスポート越しでも timer が発火することを見る。
    /// 30 秒かかるので通常は無視。`cargo test -p acp_client -- --ignored --nocapture times_out`
    #[test]
    #[ignore = "HANDSHAKE_TIMEOUT（30 秒）待つ実プロセス検証"]
    fn connect_times_out_on_silent_hang() {
        // `sleep` は stdin を読まず stdout に何も書かない＝プロセスは生きたまま応答しない無言ハング。
        let command = AgentCommand::new(
            find_in_path("sleep").expect("sleep が PATH に無い"),
            vec!["120".to_string()],
            std::env::temp_dir(),
        );
        let started = std::time::Instant::now();
        let result = futures::executor::block_on(connect_and_initialize(&command));
        let elapsed = started.elapsed();
        let error = result.expect_err("無言ハングは timeout エラーになる（無限待ちにならない）");
        assert!(
            format!("{error:#}").contains("応答しません"),
            "理由が UI に出る: {error:#}"
        );
        assert!(
            (29..45).contains(&elapsed.as_secs()),
            "HANDSHAKE_TIMEOUT 付近で返る: {elapsed:?}"
        );
    }

    /// 実プロセス検証: claude-agent-acp を起動して initialize が返るか。
    /// `cargo test -p acp_client -- --ignored --nocapture live_initialize`
    #[test]
    #[ignore = "claude-agent-acp（実プロセス）が要る"]
    fn live_initialize() {
        let cwd = std::env::current_dir().expect("cwd");
        let command = AgentCommand::claude(&cwd).expect("claude-agent-acp が PATH に無い");
        let result = futures::executor::block_on(connect_and_initialize(&command));
        println!("initialize 結果: {result:?}");
        assert!(result.is_ok(), "initialize が成功する: {result:?}");
    }

    /// 実環境の CLI status + ACP session probe を一覧確認する。
    /// `cargo test -p acp_client -- --ignored --nocapture live_auth_states`
    #[test]
    #[ignore = "ローカルの vendor CLI / 資格情報を調べる"]
    fn live_auth_states() {
        let cwd = std::env::current_dir().expect("cwd");
        let states = futures::executor::block_on(refresh_agent_auth_states(cwd, &[]));
        for (agent, state) in AGENTS.iter().zip(states) {
            println!("{}: {state:?}", agent.label);
        }
    }

    /// 実プロセス検証: 1 プロンプトを送って応答テキストが返るか。
    /// `cargo test -p acp_client -- --ignored --nocapture live_prompt`
    #[test]
    #[ignore = "claude-agent-acp（実プロセス）+ 認証が要る"]
    fn live_prompt() {
        let cwd = std::env::current_dir().expect("cwd");
        let command = AgentCommand::claude(&cwd).expect("claude-agent-acp が PATH に無い");
        let result =
            futures::executor::block_on(prompt_once(&command, "1+1は？ 数字だけで答えて。"));
        println!("prompt 応答: {result:?}");
        let text = result.expect("prompt が成功する");
        assert!(!text.trim().is_empty(), "応答が空でない");
    }

    /// 実プロセス検証: 常駐セッションが prompt を送って **逐次チャンク**を流すか。
    /// `cargo test -p acp_client -- --ignored --nocapture live_stream`
    #[test]
    #[ignore = "claude-agent-acp（実プロセス）+ 認証が要る"]
    fn live_stream() {
        let cwd = std::env::current_dir().expect("cwd");
        let command = AgentCommand::claude(&cwd).expect("claude-agent-acp が PATH に無い");
        let (prompt_tx, prompt_rx) = mpsc::unbounded();
        let (event_tx, mut event_rx) = mpsc::unbounded();
        prompt_tx
            .unbounded_send(SessionCommand::Prompt(
                "3の倍数を小さい順に5個、カンマ区切りだけで答えて。".to_string(),
            ))
            .expect("send");
        drop(prompt_tx); // 送信ハンドルを閉じる → このターン後に run_session は終了する

        let chunks = futures::executor::block_on(async move {
            let session = run_session(command, SessionPreferences::default(), prompt_rx, event_tx);
            let drain = async move {
                let mut chunks = Vec::new();
                while let Some(event) = event_rx.next().await {
                    match event {
                        AgentEvent::AgentChunk(text) => {
                            print!("{text}");
                            chunks.push(text);
                        }
                        AgentEvent::ThoughtChunk(text) => eprintln!("[think] {text}"),
                        AgentEvent::ToolStarted(info) => {
                            eprintln!("[tool] {}", info.title.unwrap_or_default())
                        }
                        AgentEvent::ToolUpdated(info) => eprintln!(
                            "[tool update] id={} completed={:?} diffs={} output={}",
                            info.id,
                            info.completed,
                            info.diffs.len(),
                            info.output.map(|text| text.lines().count()).unwrap_or(0)
                        ),
                        AgentEvent::Usage { used, size } => eprintln!("[usage] {used}/{size}"),
                        AgentEvent::SessionCost { amount, currency } => {
                            eprintln!("[cost] {amount} {currency}")
                        }
                        AgentEvent::RateLimits(limits) => eprintln!("[rate limits] {limits:?}"),
                        AgentEvent::Connectors(report) => eprintln!("[connectors] {report:?}"),
                        AgentEvent::ConnectorsReconnecting => eprintln!("[connectors] 起こし直す"),
                        AgentEvent::ConnectorsUnavailable => eprintln!("[connectors] 繋がらない"),
                        AgentEvent::TurnUsage(tokens) => eprintln!("[turn usage] {tokens:?}"),
                        AgentEvent::BackgroundWork(work) => eprintln!("[background] {work:?}"),
                        AgentEvent::Modes { modes, current } => {
                            eprintln!("[modes] current={current} available={modes:?}")
                        }
                        AgentEvent::ModeChanged(id) => eprintln!("[mode changed] {id}"),
                        AgentEvent::Configs(configs) => {
                            for config in &configs {
                                eprintln!(
                                    "[config] id={} category={:?} current={:?} choices={:?}",
                                    config.config_id,
                                    config.category,
                                    config.current(),
                                    config
                                        .choices()
                                        .iter()
                                        .map(|choice| &choice.name)
                                        .collect::<Vec<_>>()
                                );
                            }
                        }
                        AgentEvent::PermissionRequest {
                            title,
                            options,
                            respond,
                            ..
                        } => {
                            eprintln!(
                                "[permission] {title} options={:?}",
                                options.iter().map(|o| &o.label).collect::<Vec<_>>()
                            );
                            respond.unbounded_send(0).ok(); // テストでは先頭を選んで進める
                        }
                        AgentEvent::Plan(items) => eprintln!("[plan] {} items", items.len()),
                        AgentEvent::Commands(commands) => {
                            eprintln!("[commands] {} items", commands.len())
                        }
                        AgentEvent::TitleChanged(title) => eprintln!("[title] {title:?}"),
                        AgentEvent::GoalChanged(goal) => eprintln!("[goal] {goal:?}"),
                        AgentEvent::GoalControls(actions) => {
                            eprintln!("[goal controls] {actions:?}")
                        }
                        AgentEvent::ElicitationRequest {
                            message, fields, ..
                        } => eprintln!("[elicitation] {message} fields={}", fields.len()),
                        AgentEvent::TurnStarted => eprintln!("[turn started]"),
                        AgentEvent::TurnEnded { reason } => {
                            eprintln!("\n[turn ended: {reason:?}]")
                        }
                        AgentEvent::Failed(error) => eprintln!("[failed] {error}"),
                        AgentEvent::AuthRequired { choices, detail } => {
                            eprintln!("[auth required] {choices:?} {detail:?}")
                        }
                        AgentEvent::AuthLoginUrl(url) => eprintln!("[login url] {url}"),
                        AgentEvent::AuthLoginCompleted => eprintln!("[logged in]"),
                        AgentEvent::Notice(message) => eprintln!("[notice] {message}"),
                        AgentEvent::TaskEnvSkipped(names) => {
                            eprintln!("[task.env skipped] {}", names.join(", "))
                        }
                        AgentEvent::HistoryReplayed { items, omitted } => {
                            eprintln!("[history] {} items, {omitted} omitted", items.len())
                        }
                        AgentEvent::SessionStarted {
                            session_id,
                            resumed,
                            steerable,
                            ..
                        } => eprintln!(
                            "[session started] {session_id} resumed={resumed} steerable={steerable}"
                        ),
                        AgentEvent::Steered { id, outcome } => {
                            eprintln!("[steered] {id} {outcome:?}")
                        }
                        AgentEvent::SessionLost => eprintln!("[session lost]"),
                        // stderr は画面だけの物なので、ここでも終わり方だけを出す。
                        AgentEvent::ExitedAtStartup(exited) => eprintln!("[exited] {exited}"),
                    }
                }
                chunks
            };
            let (session_result, chunks) = futures::join!(session, drain);
            session_result.expect("session が正常終了する");
            chunks
        });

        println!("\n--- 受信チャンク数: {}", chunks.len());
        assert!(!chunks.is_empty(), "少なくとも 1 つの AgentChunk が来る");
    }

    // ── O2: slash コマンド一覧・会話名・目標（待機中の更新） ──

    use serde_json::json;

    fn mapped(update: v1::SessionUpdate) -> Vec<AgentEvent> {
        let mut events = Vec::new();
        session_update_events(update, |event| events.push(event));
        events
    }

    /// 目標への操作の広告（Codex の initialize `_meta.goal`・O17）: 入口は拡張メソッドだけ受け、
    /// 知らない操作（set など）は捨てる。操作が 1 つも無ければ出さない。
    #[test]
    fn goal_controls_come_from_the_initialize_meta() {
        let meta = |value: serde_json::Value| -> v1::Meta {
            serde_json::from_value(value).expect("オブジェクト")
        };
        let codex = meta(json!({"goal": {
            "version": 1,
            "controlMethod": "_session/goal",
            "actions": ["set", "pause", "resume", "clear"]
        }}));
        assert_eq!(
            goal_controls(Some(&codex)),
            Some((
                "_session/goal".to_string(),
                vec![GoalAction::Pause, GoalAction::Resume, GoalAction::Clear]
            ))
        );
        let standard =
            meta(json!({"goal": {"controlMethod": "session/prompt", "actions": ["pause"]}}));
        assert_eq!(
            goal_controls(Some(&standard)),
            None,
            "標準のメソッドは呼ばない"
        );
        let only_set =
            meta(json!({"goal": {"controlMethod": "_session/goal", "actions": ["set"]}}));
        assert_eq!(goal_controls(Some(&only_set)), None);
        assert_eq!(goal_controls(None), None);
        assert_eq!(GoalAction::Pause.as_str(), "pause");
    }

    /// サブエージェントの手順（O17）: Claude が `_meta.claudeCode.parentToolUseId` に載せる親の id を
    /// 開始にも更新にも写す。印の無い手順・空の id は親なし。
    #[test]
    fn subagent_steps_carry_their_parent_tool_call() {
        let child: v1::ToolCall = serde_json::from_value(json!({
            "toolCallId": "toolu_child",
            "title": "Read src/lib.rs",
            "kind": "read",
            "_meta": {"claudeCode": {"parentToolUseId": "toolu_task", "toolName": "Read"}}
        }))
        .expect("ToolCall をパースできる");
        let events = mapped(v1::SessionUpdate::ToolCall(child));
        let [AgentEvent::ToolStarted(started)] = events.as_slice() else {
            panic!("ToolStarted 1 つ: {events:?}");
        };
        assert_eq!(started.parent.as_deref(), Some("toolu_task"));

        let update: v1::ToolCallUpdate = serde_json::from_value(json!({
            "toolCallId": "toolu_child",
            "status": "completed",
            "_meta": {"claudeCode": {"parentToolUseId": "toolu_task"}}
        }))
        .expect("ToolCallUpdate をパースできる");
        let events = mapped(v1::SessionUpdate::ToolCallUpdate(update));
        let [AgentEvent::ToolUpdated(updated)] = events.as_slice() else {
            panic!("ToolUpdated 1 つ: {events:?}");
        };
        assert_eq!(updated.parent.as_deref(), Some("toolu_task"));

        for meta in [json!({}), json!({"claudeCode": {"parentToolUseId": ""}})] {
            let top: v1::ToolCall = serde_json::from_value(json!({
                "toolCallId": "toolu_top",
                "title": "Task",
                "_meta": meta
            }))
            .expect("ToolCall をパースできる");
            let events = mapped(v1::SessionUpdate::ToolCall(top));
            let [AgentEvent::ToolStarted(started)] = events.as_slice() else {
                panic!("ToolStarted 1 つ: {events:?}");
            };
            assert!(started.parent.is_none(), "親の印が無ければ普通の手順");
        }
    }

    /// `AvailableCommandsUpdate` は一覧まるごと（ヒント付き・ヒント無し）で `Commands` になる。
    /// `SessionInfoUpdate` は title の「値 / null / 無し」を区別し、`_meta.goal` は目標になる。
    #[test]
    fn session_updates_map_commands_titles_and_goals() {
        let commands = mapped(v1::SessionUpdate::AvailableCommandsUpdate(
            v1::AvailableCommandsUpdate::new(vec![
                v1::AvailableCommand::new("compact", "会話を要約して文脈を空ける"),
                v1::AvailableCommand::new("review", "変更をレビューする").input(
                    v1::AvailableCommandInput::Unstructured(v1::UnstructuredCommandInput::new(
                        "optional review instructions",
                    )),
                ),
                v1::AvailableCommand::new("mcp:github:pr", "PR を作る").input(
                    v1::AvailableCommandInput::Unstructured(v1::UnstructuredCommandInput::new(
                        "  ",
                    )),
                ),
            ]),
        ));
        let [AgentEvent::Commands(commands)] = commands.as_slice() else {
            panic!("Commands 1 つ: {commands:?}");
        };
        assert_eq!(
            commands,
            &vec![
                SlashCommand {
                    name: "compact".into(),
                    description: "会話を要約して文脈を空ける".into(),
                    hint: None,
                },
                SlashCommand {
                    name: "review".into(),
                    description: "変更をレビューする".into(),
                    hint: Some("optional review instructions".into()),
                },
                SlashCommand {
                    name: "mcp:github:pr".into(),
                    description: "PR を作る".into(),
                    hint: None,
                },
            ],
            "空白だけのヒントはヒント無し扱い"
        );

        let titled = mapped(v1::SessionUpdate::SessionInfoUpdate(
            v1::SessionInfoUpdate::new().title("ログイン修正"),
        ));
        assert!(
            matches!(titled.as_slice(), [AgentEvent::TitleChanged(Some(title))] if title == "ログイン修正"),
            "{titled:?}"
        );
        let cleared = mapped(v1::SessionUpdate::SessionInfoUpdate(
            v1::SessionInfoUpdate::new().title(None),
        ));
        assert!(
            matches!(cleared.as_slice(), [AgentEvent::TitleChanged(None)]),
            "null は名前を消す: {cleared:?}"
        );

        let mut goal_meta = serde_json::Map::new();
        goal_meta.insert(
            "goal".into(),
            json!({"objective": " テストを緑にする ", "status": "paused", "tokensUsed": 12}),
        );
        let goal = mapped(v1::SessionUpdate::SessionInfoUpdate(
            v1::SessionInfoUpdate::new().meta(goal_meta),
        ));
        assert_eq!(
            goal.len(),
            1,
            "title の無い通知で会話名を消さない（目標だけ）: {goal:?}"
        );
        assert!(
            matches!(
                &goal[0],
                AgentEvent::GoalChanged(Some(AgentGoal { objective, status: GoalStatus::Paused }))
                    if objective == "テストを緑にする"
            ),
            "{goal:?}"
        );
        let mut goal_cleared = serde_json::Map::new();
        goal_cleared.insert("goal".into(), serde_json::Value::Null);
        let cleared_goal = mapped(v1::SessionUpdate::SessionInfoUpdate(
            v1::SessionInfoUpdate::new().meta(goal_cleared),
        ));
        assert!(
            matches!(cleared_goal.as_slice(), [AgentEvent::GoalChanged(None)]),
            "{cleared_goal:?}"
        );
        // Claude のファイル変更報告のような `_meta` だけの通知は何も出さない。
        let mut other_meta = serde_json::Map::new();
        other_meta.insert("jetbrains".into(), json!({"air": {}}));
        assert!(mapped(v1::SessionUpdate::SessionInfoUpdate(
            v1::SessionInfoUpdate::new().meta(other_meta)
        ))
        .is_empty());
    }

    /// `usage_update`（claude-agent-acp が送る実際の形）: 文脈の使用量に加えて、ターンの結果の
    /// `cost`（会話の累計）と、`rate_limit_event` の中継 `_meta["_claude/rateLimit"]` を捨てずに流す。
    #[test]
    fn usage_updates_carry_cost_and_rate_limits() {
        let result: v1::SessionUpdate = serde_json::from_value(json!({
            "sessionUpdate": "usage_update",
            "used": 52_000,
            "size": 200_000,
            "cost": {"amount": 1.25, "currency": "USD"},
            "_meta": {"_claude/model": "claude-opus-5[1m]"}
        }))
        .expect("usage_update を読める");
        let events = mapped(result);
        assert!(
            matches!(
                events.as_slice(),
                [
                    AgentEvent::Usage { used: 52_000, size: 200_000 },
                    AgentEvent::SessionCost { amount, currency },
                ] if (*amount - 1.25).abs() < 1e-9 && currency == "USD"
            ),
            "{events:?}"
        );

        let rate_limit: v1::SessionUpdate = serde_json::from_value(json!({
            "sessionUpdate": "usage_update",
            "used": 52_000,
            "size": 200_000,
            "_meta": {
                "_claude/rateLimit": {
                    "status": "allowed_warning",
                    "resetsAt": 1_790_000_000,
                    "rateLimitType": "five_hour",
                    "utilization": 0.85,
                    "unifiedWindows": {
                        "five_hour": {"utilization": 0.85, "resetsAt": 1_790_000_000},
                        "seven_day": {"utilization": 0.2, "resetsAt": 1_790_400_000}
                    }
                },
                "_claude/model": "claude-opus-5[1m]"
            }
        }))
        .expect("usage_update を読める");
        let events = mapped(rate_limit);
        let [AgentEvent::Usage { .. }, AgentEvent::RateLimits(limits)] = events.as_slice() else {
            panic!("Usage と RateLimits: {events:?}");
        };
        assert_eq!(limits.status, Some(usage::LimitStatus::Warning));
        assert_eq!(limits.windows.len(), 2);

        // 壊れた cost（負）は流さない。rate limit の無い `_meta` も何も足さない。
        let odd: v1::SessionUpdate = serde_json::from_value(json!({
            "sessionUpdate": "usage_update",
            "used": 1,
            "size": 2,
            "cost": {"amount": -3.0, "currency": "USD"},
            "_meta": {"_claude/origin": {"kind": "task-notification"}}
        }))
        .expect("usage_update を読める");
        assert!(
            matches!(
                mapped(odd).as_slice(),
                [AgentEvent::Usage { used: 1, size: 2 }]
            ),
            "負のコストは捨てる"
        );
    }

    /// 偽エージェント: prompt を受けると、ターン中に rate limit とコストを送り、`_meta.quota` 付きで
    /// 応答する（claude-agent-acp の `turnOutcome` と同じ形）。
    const AGENT_THAT_REPORTS_USAGE: &str = r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def update(sid, body):
    send({"jsonrpc": "2.0", "method": "session/update",
          "params": {"sessionId": sid, "update": body}})

for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid,
              "result": {"protocolVersion": params.get("protocolVersion", 1)}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "sess-1"}})
    elif method == "session/prompt":
        sid = params["sessionId"]
        update(sid, {"sessionUpdate": "usage_update", "used": 900, "size": 200000,
                     "_meta": {"_claude/rateLimit": {"status": "allowed", "rateLimitType": "five_hour",
                                                     "resetsAt": 1790000000, "utilization": 0.42}}})
        update(sid, {"sessionUpdate": "agent_message_chunk",
                     "content": {"type": "text", "text": "done"}})
        update(sid, {"sessionUpdate": "usage_update", "used": 1200, "size": 200000,
                     "cost": {"amount": 0.37, "currency": "USD"}})
        send({"jsonrpc": "2.0", "id": rid, "result": {
            "stopReason": "end_turn",
            "usage": {"inputTokens": 10, "outputTokens": 20, "cachedReadTokens": 30,
                      "cachedWriteTokens": 40, "totalTokens": 100},
            "_meta": {"quota": {
                "token_count": {"totalTokens": 100, "inputTokens": 10, "cachedInputTokens": 30,
                                "cachedWriteTokens": 40, "outputTokens": 20,
                                "reasoningOutputTokens": 0},
                "model_usage": [{"model": "claude-opus-5[1m]", "token_count": {
                    "totalTokens": 100, "inputTokens": 10, "cachedInputTokens": 30,
                    "cachedWriteTokens": 40, "outputTokens": 20, "reasoningOutputTokens": 0}}]}}}})
        sys.exit(0)
"#;

    /// ターンの終わりの `_meta.quota` は `TurnUsage` になり、`TurnEnded` より先に届く。ターン中の
    /// コストと rate limit も流れる。
    #[test]
    fn turn_usage_arrives_before_turn_end() {
        let Some((outcome, events)) = run_fake_agent_until_session_ends(
            AGENT_THAT_REPORTS_USAGE,
            SessionPreferences::default(),
            Some("やって"),
        ) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        outcome.expect("セッションは正常終了する");
        let usage_at = events
            .iter()
            .position(|event| {
                matches!(
                    event,
                    AgentEvent::TurnUsage(usage::TurnTokens {
                        input: 10,
                        output: 20,
                        cached_read: 30,
                        cached_write: 40,
                        total: 100,
                    })
                )
            })
            .unwrap_or_else(|| panic!("TurnUsage が届く: {events:?}"));
        let ended_at = events
            .iter()
            .position(|event| matches!(event, AgentEvent::TurnEnded { .. }))
            .unwrap_or_else(|| panic!("TurnEnded が届く: {events:?}"));
        assert!(
            usage_at < ended_at,
            "TurnUsage は TurnEnded の前: {events:?}"
        );
        assert!(
            events.iter().any(|event| matches!(
                event,
                AgentEvent::SessionCost { amount, .. } if (*amount - 0.37).abs() < 1e-9
            )),
            "{events:?}"
        );
        assert!(
            events.iter().any(
                |event| matches!(event, AgentEvent::RateLimits(limits) if limits.windows.len() == 1)
            ),
            "{events:?}"
        );
    }

    /// slash コマンドは本文 1 ブロックだけで送る（先頭 = 末尾 = `/…`）。Claude は末尾、Codex は
    /// 先頭のブロックをコマンドとして読むため、1 ブロックでないとどちらかで効かない。
    #[test]
    fn a_slash_command_travels_as_a_single_text_block() {
        let (event_tx, _event_rx) = mpsc::unbounded();
        let blocks = prompt_blocks("/review 認証まわり".into(), Vec::new(), true, &event_tx);
        let [v1::ContentBlock::Text(text)] = blocks.as_slice() else {
            panic!("本文 1 ブロックだけ: {blocks:?}");
        };
        assert_eq!(text.text, "/review 認証まわり");
    }

    /// 偽エージェントを立て、prompt を送らずに `until` が満たされるまで（最長 10 秒）イベントを
    /// 集め、送信路を閉じてセッションを終わらせる（待機中に届く更新の検証用）。
    fn collect_idle_events(
        script: &str,
        until: impl Fn(&[AgentEvent]) -> bool,
    ) -> Option<Vec<AgentEvent>> {
        use futures::future::FutureExt as _;
        let command = fake_agent_command(script)?;
        let (command_tx, command_rx) = mpsc::unbounded::<SessionCommand>();
        let (event_tx, mut event_rx) = mpsc::unbounded();
        Some(futures::executor::block_on(async move {
            let session = run_session(command, SessionPreferences::default(), command_rx, event_tx);
            let collect = async move {
                let mut seen = Vec::new();
                // 上限は偽エージェント（python）の起動込み。テストが並んで重い Windows のランナーでは
                // 起動だけで 10 秒近くかかり、届く前に打ち切っていた（PR #30 の check-windows）。
                // 条件がそろえばすぐ抜けるので、長くしても通る時は遅くならない（固まった時の保険）。
                let deadline =
                    blocking::unblock(|| std::thread::sleep(Duration::from_secs(60))).fuse();
                futures::pin_mut!(deadline);
                loop {
                    let next = event_rx.next().fuse();
                    futures::pin_mut!(next);
                    futures::select! {
                        event = next => match event {
                            Some(event) => {
                                seen.push(event);
                                if until(&seen) {
                                    break;
                                }
                            }
                            None => break,
                        },
                        () = deadline => break,
                    }
                }
                drop(command_tx);
                while let Some(event) = event_rx.next().await {
                    seen.push(event);
                }
                seen
            };
            let (outcome, seen) = futures::join!(session, collect);
            outcome.expect("セッションは正常終了する");
            seen
        }))
    }

    /// 偽エージェント: `session/new` に答えた直後（prompt は来ない）にコマンド一覧を 2 回
    /// （2 回目は全量の差し替え）、`_meta` だけの `session_info_update`、会話名を送る。
    const AGENT_WITH_IDLE_UPDATES: &str = r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def update(sid, body):
    send({"jsonrpc": "2.0", "method": "session/update",
          "params": {"sessionId": sid, "update": body}})

for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid,
              "result": {"protocolVersion": params.get("protocolVersion", 1)}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "sess-1"}})
        update("sess-1", {"sessionUpdate": "available_commands_update",
                          "availableCommands": [
                              {"name": "compact", "description": "Compact", "input": None},
                              {"name": "review", "description": "Review",
                               "input": {"hint": "instructions"}}]})
        update("sess-1", {"sessionUpdate": "available_commands_update",
                          "availableCommands": [
                              {"name": "compact", "description": "Compact", "input": None},
                              {"name": "goal", "description": "Set a goal",
                               "input": {"hint": "[<objective>|clear]"}},
                              {"name": "mcp:github:pr", "description": "Open a PR"}]})
        update("sess-1", {"sessionUpdate": "session_info_update",
                          "_meta": {"jetbrains": {"air": {}}}})
        update("sess-1", {"sessionUpdate": "session_info_update",
                          "title": "ログイン修正", "updatedAt": "2026-09-26T00:00:00Z"})
"#;

    /// 回帰テスト（O2）: 待機中（ターンの外）に届く更新も読む。以前の待機ループは command と
    /// EOF しか待たず、`session/new` 直後のコマンド一覧も、ターン後に付く会話名も、次の prompt を
    /// 送るまで UI に届かなかった。prompt を 1 通も送らずに両方が届くことを確かめる。
    #[test]
    fn commands_and_title_reach_the_ui_while_idle() {
        let Some(events) = collect_idle_events(AGENT_WITH_IDLE_UPDATES, |events| {
            events
                .iter()
                .any(|event| matches!(event, AgentEvent::TitleChanged(_)))
        }) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        let lists: Vec<Vec<String>> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::Commands(commands) => Some(
                    commands
                        .iter()
                        .map(|command| command.name.clone())
                        .collect(),
                ),
                _ => None,
            })
            .collect();
        assert_eq!(
            lists,
            vec![
                vec!["compact".to_string(), "review".to_string()],
                vec![
                    "compact".to_string(),
                    "goal".to_string(),
                    "mcp:github:pr".to_string()
                ],
            ],
            "一覧は届いた順に、毎回全量で流れる: {events:?}"
        );
        let titles: Vec<Option<String>> = events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::TitleChanged(title) => Some(title.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            titles,
            vec![Some("ログイン修正".to_string())],
            "`_meta` だけの通知は名前を消さない: {events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, AgentEvent::TurnStarted)),
            "prompt は送っていない: {events:?}"
        );
    }

    /// 偽エージェント: prompt を受けずに、裏のコマンドの開始・起床の予約・自分から動き直した走りを
    /// 送る（claude-agent-acp 0.117.1 から届いた形）。
    const AGENT_WITH_BACKGROUND_WORK: &str = r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def sdk(message):
    send({"jsonrpc": "2.0", "method": "_claude/sdkMessage",
          "params": {"sessionId": "sess-1", "message": dict(message, type="system")}})

for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid,
              "result": {"protocolVersion": params.get("protocolVersion", 1)}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "sess-1"}})
        sdk({"subtype": "background_tasks_changed",
             "tasks": [{"task_id": "b1", "task_type": "local_bash", "description": "Wait for CI"}]})
        send({"jsonrpc": "2.0", "method": "session/update",
              "params": {"sessionId": "sess-1",
                         "update": {"sessionUpdate": "tool_call_update", "toolCallId": "toolu_1",
                                    "_meta": {"claudeCode": {
                                        "toolName": "ScheduleWakeup",
                                        "toolResponse": {"scheduledFor": 1798018020000,
                                                         "clampedDelaySeconds": 1500,
                                                         "wasClamped": False}}}}}})
        sdk({"subtype": "background_tasks_changed", "tasks": []})
        sdk({"subtype": "session_state_changed", "state": "running"})
        send({"jsonrpc": "2.0", "method": "session/update",
              "params": {"sessionId": "sess-1",
                         "update": {"sessionUpdate": "agent_message_chunk",
                                    "content": {"type": "text", "text": "CI passed"}}}})
        sdk({"subtype": "session_state_changed", "state": "idle"})
"#;

    /// ターンの外で続いている仕事は、変わるたびに全量で UI へ届く（自分から動き直した本文も流れるが、
    /// ターンの始まりと終わりは出ない＝これが無いと UI は待っていることを知れない）。
    #[test]
    fn background_work_reaches_the_ui_outside_a_turn() {
        let work = |events: &[AgentEvent]| -> Vec<background::BackgroundWork> {
            events
                .iter()
                .filter_map(|event| match event {
                    AgentEvent::BackgroundWork(work) => Some(work.clone()),
                    _ => None,
                })
                .collect()
        };
        let Some(events) =
            collect_idle_events(AGENT_WITH_BACKGROUND_WORK, |events| work(events).len() == 5)
        else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        let seen: Vec<(usize, bool, usize)> = work(&events)
            .iter()
            .map(|work| (work.tasks, work.running, work.wakeups.len()))
            .collect();
        assert_eq!(
            seen,
            vec![
                (1, false, 0),
                (1, false, 1),
                (0, false, 1),
                (0, true, 1),
                (0, false, 1),
            ],
            "{events:?}"
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, AgentEvent::AgentChunk(text) if text == "CI passed")),
            "{events:?}"
        );
        assert!(
            !events.iter().any(|event| matches!(
                event,
                AgentEvent::TurnStarted | AgentEvent::TurnEnded { .. }
            )),
            "{events:?}"
        );
    }

    /// 偽エージェント: `session/load` の最中に履歴の本文・コマンド一覧・会話名を流してから応答する。
    const AGENT_THAT_REPLAYS_STATE_ON_LOAD: &str = r#"
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def update(sid, body):
    send({"jsonrpc": "2.0", "method": "session/update",
          "params": {"sessionId": sid, "update": body}})

for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid,
              "result": {"protocolVersion": params.get("protocolVersion", 1),
                         "agentCapabilities": {"loadSession": True}}})
    elif method == "session/load":
        sid = params["sessionId"]
        update(sid, {"sessionUpdate": "agent_message_chunk",
                     "content": {"type": "text", "text": "old history"}})
        update(sid, {"sessionUpdate": "available_commands_update",
                     "availableCommands": [{"name": "compact", "description": "Compact"}]})
        update(sid, {"sessionUpdate": "session_info_update", "title": "前回の会話"})
        send({"jsonrpc": "2.0", "id": rid, "result": {}})
    elif method == "session/prompt":
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
        sys.exit(0)
"#;

    /// `session/load` の再生は本文を捨てる（二重表示しない）が、状態（コマンド一覧・会話名）は
    /// 捨てずに UI へ流す。
    #[test]
    fn resume_keeps_replayed_state_but_drops_replayed_history() {
        let preferences = SessionPreferences {
            resume: Some("prev-1".into()),
            ..SessionPreferences::default()
        };
        let Some((outcome, events)) = run_fake_agent_until_session_ends(
            AGENT_THAT_REPLAYS_STATE_ON_LOAD,
            preferences,
            Some("続き"),
        ) else {
            eprintln!("python3 が PATH に無いためスキップ");
            return;
        };
        outcome.expect("セッションは正常終了する");
        assert!(
            !events.iter().any(
                |event| matches!(event, AgentEvent::AgentChunk(text) if text == "old history")
            ),
            "再生された本文は流さない: {events:?}"
        );
        assert!(
            events.iter().any(|event| matches!(
                event,
                AgentEvent::Commands(commands) if commands.len() == 1 && commands[0].name == "compact"
            )),
            "再生中のコマンド一覧は流す: {events:?}"
        );
        assert!(
            events.iter().any(|event| matches!(
                event,
                AgentEvent::TitleChanged(Some(title)) if title == "前回の会話"
            )),
            "再生中の会話名も流す: {events:?}"
        );
    }
}

/// remote での解決は「見つからない」と「探せなかった」を混ぜない（2026-09-08 の実バグ:
/// SSH 再接続の失敗が「claude-agent-acp が見つかりません」になっていた）。
#[cfg(test)]
mod resolve_on_host_tests {
    use super::*;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    /// remote の `command -v` の返事を台本で決める偽 host。
    enum Probe {
        /// SSH が切れていて探しに行けない。
        Unreachable,
        /// 探せたが無い。
        Missing,
        /// 見つかった。
        Found,
    }

    struct FakeRemote {
        inner: Arc<dyn Host>,
        probe: Probe,
        /// (流した script, 再送可で来たか)
        calls: Mutex<Vec<(String, bool)>>,
    }

    impl FakeRemote {
        fn new(probe: Probe) -> Self {
            Self {
                inner: LocalHost::shared(),
                probe,
                calls: Mutex::new(Vec::new()),
            }
        }

        fn answer(&self, spec: &CommandSpec, retry_safe: bool) -> Result<host::CommandOutput> {
            let script = spec.args.get(1).cloned().unwrap_or_default();
            self.calls
                .lock()
                .expect("calls lock")
                .push((script, retry_safe));
            match self.probe {
                Probe::Unreachable => {
                    anyhow::bail!("Remote SSH 再接続に失敗: OpenSSH の接続に失敗: exit status: 255")
                }
                Probe::Missing => Ok(host::CommandOutput {
                    status_code: Some(1),
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                }),
                Probe::Found => Ok(host::CommandOutput {
                    status_code: Some(0),
                    stdout: b"/remote/bin/claude-agent-acp\n".to_vec(),
                    stderr: Vec::new(),
                }),
            }
        }
    }

    impl Host for FakeRemote {
        fn id(&self) -> &str {
            "fake-remote"
        }
        fn display_name(&self) -> &str {
            "fake-remote"
        }
        fn is_remote(&self) -> bool {
            true
        }
        fn host_for_project(&self, path: &Path) -> Result<Arc<dyn Host>> {
            self.inner.host_for_project(path)
        }
        fn canonicalize(&self, path: &Path) -> Result<PathBuf> {
            self.inner.canonicalize(path)
        }
        fn metadata(&self, path: &Path) -> Result<host::HostMetadata> {
            self.inner.metadata(path)
        }
        fn read_dir(&self, path: &Path) -> Result<Vec<host::HostEntry>> {
            self.inner.read_dir(path)
        }
        fn read_file(&self, path: &Path) -> Result<host::FileContent> {
            self.inner.read_file(path)
        }
        fn write_file(
            &self,
            path: &Path,
            bytes: &[u8],
            condition: host::WriteCondition,
        ) -> Result<host::FileRevision> {
            self.inner.write_file(path, bytes, condition)
        }
        fn list_files(&self, root: &Path, limit: usize) -> Result<Vec<PathBuf>> {
            self.inner.list_files(root, limit)
        }
        fn search_project(
            &self,
            root: &Path,
            spec: &host::TextSearchSpec,
            file_limit: usize,
        ) -> Result<Vec<host::TextSearchHit>> {
            self.inner.search_project(root, spec, file_limit)
        }
        fn run_command(&self, spec: &CommandSpec) -> Result<host::CommandOutput> {
            self.answer(spec, false)
        }
        fn run_command_retry_safe(&self, spec: &CommandSpec) -> Result<host::CommandOutput> {
            self.answer(spec, true)
        }
        fn spawn_process(&self, spec: &CommandSpec) -> Result<host::HostProcess> {
            self.inner.spawn_process(spec)
        }
        fn terminal_launch(&self, cwd: &Path) -> Result<Option<host::TerminalLaunch>> {
            self.inner.terminal_launch(cwd)
        }
    }

    fn claude() -> &'static AgentKind {
        AgentKind::by_label("Claude Code").expect("Claude Code は組み込みカタログにある")
    }

    /// SSH が切れているときは `Err`（原因文つき）。`Ok(None)`＝「見つからない」にしない。
    #[test]
    fn unreachable_remote_is_an_error_not_missing() {
        let host = FakeRemote::new(Probe::Unreachable);
        let message = match claude().resolve_command_on(&host, "/work", None, None) {
            Err(error) => format!("{error:#}"),
            Ok(resolved) => panic!(
                "探しに行けないなら Err（見つかった扱い: {}）",
                resolved.is_some()
            ),
        };
        assert!(message.contains("探せない"), "文脈が付く: {message}");
        assert!(
            message.contains("exit status: 255"),
            "原因文が残る: {message}"
        );
    }

    /// 探せたが無いなら `Ok(None)`（bin も npx も無い）。
    #[test]
    fn missing_on_remote_is_none() {
        let host = FakeRemote::new(Probe::Missing);
        let resolved = claude()
            .resolve_command_on(&host, "/work", None, None)
            .expect("探せている");
        assert!(resolved.is_none());
        let calls = host.calls.lock().expect("calls lock");
        assert_eq!(calls.len(), 2, "bin → npx の順に 2 回探す: {calls:?}");
    }

    /// 見つかったら remote のパスで組む。探索は**再送可**で流す（切断直後の 1 発目で落とさない）。
    #[test]
    fn found_on_remote_uses_retry_safe_probe() {
        let host = FakeRemote::new(Probe::Found);
        let resolved = claude()
            .resolve_command_on(&host, "/work", None, None)
            .expect("探せている")
            .expect("見つかる");
        assert_eq!(resolved.path, PathBuf::from("/remote/bin/claude-agent-acp"));
        let calls = host.calls.lock().expect("calls lock");
        assert!(
            calls.iter().all(|(_, retry_safe)| *retry_safe),
            "command -v は再送可で送る: {calls:?}"
        );
    }
}
