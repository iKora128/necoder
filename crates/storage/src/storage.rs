//! storage — ローカル永続化 DB（Turso = SQLite の pure-Rust 再実装・MIT）。
//!
//! ARCHITECTURE §7 / DECISIONS 決定ログ 2026-07-16。用途は hot exit / スレッド永続化 /
//! ターンごとの使用量（O11）/ checkpoint メタに**限定**（設定・todos.md は「ファイルが真実」のまま）。
//! Turso の型はこの crate の外に漏らさない（成熟度問題が出たら rusqlite へ 1 crate 差し替え）。
//!
//! **スレッドモデル**: Turso の API は async だが、GPUI に runtime を持ち込まないため
//! 専用ワーカースレッド 1 本 + チャネルで直列化し、外へは**ブロッキング API** を見せる。
//! 呼び出し側（workspace）は GPUI の background executor から呼ぶこと（UI スレッド禁止 — §9）。

use anyhow::{Context as _, Result};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{SystemTime, UNIX_EPOCH};

/// ワーカーへ送る 1 ジョブ（DB 接続上で実行するクロージャ）。
type Job = Box<dyn FnOnce(&turso::Connection) + Send>;

/// ローカル DB のハンドル。クローンは薄い（内部はチャネルの送信側）。
#[derive(Clone)]
pub struct Storage {
    sender: mpsc::Sender<Job>,
}

/// Task lifecycle の単一定義（FLEET-CONTROL-PLAN P0）。GUI / CLI / MCP はこの enum を共有し、
/// 文字列は DB とプロセス境界（CLI 引数・MCP 引数）だけに現れる。
/// IntegrationSpace は phase ではなく [`SpaceKind::Integration`]（space の種別・別軸）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TaskPhase {
    Planned,
    Working,
    Blocked,
    ReviewReady,
    ChangesRequested,
    MergeReady,
    Integrating,
    Integrated,
    Failed,
    Archived,
}

impl TaskPhase {
    /// 遷移パイプライン等での列挙用（宣言順 = lifecycle の概ねの進行順）。
    pub const ALL: [TaskPhase; 10] = [
        TaskPhase::Planned,
        TaskPhase::Working,
        TaskPhase::Blocked,
        TaskPhase::ReviewReady,
        TaskPhase::ChangesRequested,
        TaskPhase::MergeReady,
        TaskPhase::Integrating,
        TaskPhase::Integrated,
        TaskPhase::Failed,
        TaskPhase::Archived,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::Working => "working",
            Self::Blocked => "blocked",
            Self::ReviewReady => "review_ready",
            Self::ChangesRequested => "changes_requested",
            Self::MergeReady => "merge_ready",
            Self::Integrating => "integrating",
            Self::Integrated => "integrated",
            Self::Failed => "failed",
            Self::Archived => "archived",
        }
    }

    /// 厳密 parse。境界（CLI/MCP）では None を「不正な phase」エラーにし、
    /// DB 復元では `unwrap_or(TaskPhase::Planned)` で寛容に読む。
    pub fn from_str(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|phase| phase.as_str() == value)
    }
}

/// Space の種別。IntegrationSpace（統合先の本流 worktree）は Task lifecycle を持たない。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceKind {
    Integration,
    Task,
}

impl SpaceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Integration => "integration",
            Self::Task => "task",
        }
    }
}

/// Fleet mode の永続的な作業単位。UI のセル位置ではなく stable `id` を主キーにし、
/// worktree を閉じたりレール順を変えても Task の同一性を保つ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskSpaceRecord {
    pub id: String,
    /// 同一 Git repository（remote host を含む）を束ねるキー。
    pub repository_id: String,
    pub root: PathBuf,
    pub branch: Option<String>,
    pub title: String,
    /// Integration か Task か。DB 上は phase 列に `integration` を書く互換表現
    /// （既存 DB を migration なしで読めるようにするため・storage 内に閉じる）。
    pub kind: SpaceKind,
    pub phase: TaskPhase,
    pub base_oid: Option<String>,
    pub head_oid: Option<String>,
    pub result_summary: Option<String>,
    /// この Task が待つ他 Task の id（P6・依存待ち）。DB は追加テーブル `task_deps`
    /// （既存 DB を migration なしで拡張するため列追加はしない）。
    pub depends_on: Vec<String>,
    /// この Task を切った元の Task の id（O21・A07・親子）。DB は追加テーブル `task_parents`。
    /// upsert は `Some` の時だけ書く（親を知らない書き手＝CLI の更新などが親子を消さない）。
    pub parent: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl TaskSpaceRecord {
    /// DB の phase 列に書く値（kind=Integration は sentinel `integration`）。
    fn phase_column(&self) -> &'static str {
        match self.kind {
            SpaceKind::Integration => "integration",
            SpaceKind::Task => self.phase.as_str(),
        }
    }

    /// DB の phase 列から (kind, phase) を復元する。未知の値は Task/Planned に落とす。
    fn parse_phase_column(value: &str) -> (SpaceKind, TaskPhase) {
        if value == "integration" {
            (SpaceKind::Integration, TaskPhase::Planned)
        } else {
            (
                SpaceKind::Task,
                TaskPhase::from_str(value).unwrap_or(TaskPhase::Planned),
            )
        }
    }
}

/// Chat モードのスレッド 1 本ぶんの付帯情報（[`Storage::load_thread_chats`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadChatRecord {
    pub thread_id: String,
    /// チャットのフォルダ（絶対パス）。まだ 1 通も送っていなければ `None`。
    pub dir: Option<String>,
    pub pinned: bool,
    /// ユーザーが渡したファイル・フォルダ（絶対パス・渡した順）。
    pub attachments: Vec<String>,
    /// そのうち、書き込みを「このチャットでは以後許可」にしたもの。
    pub write_grants: Vec<String>,
}

/// 変更レビューの注記の状態（未送信 / 送信済み / 解決）。文字列は DB の中だけに現れる。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReviewNoteState {
    Unsent,
    Sent,
    Resolved,
}

impl ReviewNoteState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unsent => "unsent",
            Self::Sent => "sent",
            Self::Resolved => "resolved",
        }
    }

    /// 未知の値は未送信として読む（送り損ねて消えるより、もう一度送れる方が安全）。
    pub fn from_str_lossy(value: &str) -> Self {
        match value {
            "sent" => Self::Sent,
            "resolved" => Self::Resolved,
            _ => Self::Unsent,
        }
    }
}

/// 変更レビューの注記 1 件（[`Storage::load_review_notes`]）。`scope` は束ねる単位（Fleet = Task・
/// Editor = プロジェクトの TaskSpace id）。`target` は対象（diff の行・将来はページの要素）の JSON で、
/// 中身は呼び出し側が決める（storage は解釈しない）。種別だけは `target_kind` に出して絞り込める。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewNoteRecord {
    pub id: String,
    pub scope: String,
    pub target_kind: String,
    pub target: String,
    pub body: String,
    pub state: ReviewNoteState,
    /// 最後にエージェントへ送った時刻（unix ms）。解決を戻す時に「送信済み」へ戻す手掛かり。
    pub sent_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// ターン 1 回分の使用量（O11・[`Storage::record_turn_usage`]）。値はエージェントの報告のまま。
/// **報告が無い値は `None` のまま書く**（0 と書かない＝使っていないと断定しない・R08）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TurnUsageRecord {
    pub thread_id: String,
    /// 話したエージェントのラベル（`threads.agent` と同じ綴り。例 `Claude Code`）。
    pub agent: String,
    /// ターンが終わった時刻（unix ms）。日別の集計の鍵。
    pub ended_at: i64,
    /// このターンのトークン。エージェントが報告しなければ `None`（台帳には NULL）。
    pub tokens: Option<TurnTokenCounts>,
    /// このターンの推定コスト（USD）。エージェントが出さなければ `None`。実際の請求額ではない。
    pub cost_usd: Option<f64>,
    /// エージェントが報告した会話の累計コスト（USD）。次のターンの差分の基準。
    pub session_cost_usd: Option<f64>,
}

/// ターンのトークンの内訳（エージェントの報告のまま）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TurnTokenCounts {
    pub input: u64,
    pub output: u64,
    pub cached_read: u64,
    pub cached_write: u64,
    pub total: u64,
}

/// 日付 × エージェントの集計 1 行（[`Storage::daily_usage`]・Stats 画面）。
#[derive(Debug, Clone, PartialEq)]
pub struct DailyUsage {
    /// ローカル日付の通し日数（1970-01-01 = 0）。
    pub day: i64,
    pub agent: String,
    pub turns: i64,
    /// トークンの合計。その日そのエージェントのターンにトークンの報告が 1 つも無ければ `None`。
    pub total_tokens: Option<i64>,
    /// トークンの報告があったターンの数（`turns` より少なければ、合計は報告のあった分だけ＝下限）。
    pub token_turns: i64,
    /// 推定コストの合計（USD）。その日そのエージェントのターンにコストの報告が 1 つも無ければ `None`。
    pub cost_usd: Option<f64>,
    /// コストの報告があったターンの数（`turns` より少なければ、合計は報告のあった分だけ＝下限）。
    pub cost_turns: i64,
}

/// 全文検索の 1 件（[`Storage::search_thread_turns`]・O15）。1 スレッド 1 件＝そのスレッドで一致した
/// 最新の発話。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnSearchHit {
    pub thread_id: String,
    pub thread_name: String,
    /// スレッドの持ち主（`threads.project`）。TaskSpace の stable id・Chat は `necoder:chat`・
    /// 旧版の行はプロジェクトの表示名。
    pub project: String,
    pub color_index: i64,
    pub archived: bool,
    /// 一致した turn の行 id（開くとき、そこまで読み込む目印）。
    pub turn_id: i64,
    /// `user` / `agent`。
    pub role: String,
    /// 一致の周りの抜粋（最初の一致の [`SEARCH_EXCERPT_BEFORE`] 文字前から最大
    /// [`SEARCH_EXCERPT_CHARS`] 文字）。本文を丸ごとは返さない（長い発話で結果が膨らまない）。
    /// 前後を切った側には `…` を付ける。
    pub excerpt: String,
    /// 一致した turn の時刻（unix ms）。
    pub created_at: i64,
    /// スレッドの開始時刻と、人が最後に入力した時刻（unix ms・[`Storage::load_all_threads`] と同じ導出）。
    /// 一致からスレッドを開く時、復元したスレッドのメタに使う。
    pub thread_created_at: i64,
    pub thread_last_input_at: Option<i64>,
}

/// 全文検索の抜粋: 最初の一致の何文字前から切り出すか。
pub const SEARCH_EXCERPT_BEFORE: i64 = 80;
/// 全文検索の抜粋: 1 件で返す最大の文字数（本文を丸ごと返さない＝結果の大きさに上限を置く）。
pub const SEARCH_EXCERPT_CHARS: i64 = 400;
/// 全文検索の 1 回で返す件数の上限（呼び手の `limit` もこれで頭打ちにする）。
pub const SEARCH_MAX_HITS: usize = 200;
/// 検索語の長さの上限（文字）。これより長い語は頭だけで探す。
pub const SEARCH_QUERY_MAX_CHARS: usize = 200;

/// Task lifecycle の追記イベント。wait/orchestration は transient な UI state ではなく
/// このログと `task_spaces.phase` を読む。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskEventRecord {
    pub id: i64,
    pub task_id: String,
    pub kind: String,
    pub payload: String,
    pub created_at: i64,
}

/// リポジトリで絞った台帳の 1 件（Captain の wake の素材・FLEET-V2 §5.3）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryEvent {
    pub event: TaskEventRecord,
    /// その Task の題名。分解案の出来事など、Task に付かないものは `None`。
    pub title: Option<String>,
}

/// 分解案の裁き（FLEET-V2 §5.5）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProposalStatus {
    Pending,
    Approved,
    Rejected,
}

impl ProposalStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ProposalStatus::Pending => "pending",
            ProposalStatus::Approved => "approved",
            ProposalStatus::Rejected => "rejected",
        }
    }

    pub fn from_str(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(ProposalStatus::Pending),
            "approved" => Some(ProposalStatus::Approved),
            "rejected" => Some(ProposalStatus::Rejected),
            _ => None,
        }
    }
}

/// 分解案をもう裁けない（別の窓が先に裁いた・DB に無い）。DB そのものの失敗と分けるための型
/// （画面は、DB の失敗ならカードを戻して押し直せるようにし、これならカードを戻さない・R09）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposalNotPending {
    pub id: String,
    /// DB に行が無い（`false` = 行はあるが、もう裁かれている）。
    pub missing: bool,
}

impl std::fmt::Display for ProposalNotPending {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.missing {
            write!(formatter, "分解案が見つからない: {}", self.id)
        } else {
            write!(formatter, "分解案はもう裁かれている: {}", self.id)
        }
    }
}

impl std::error::Error for ProposalNotPending {}

/// Captain の分解案（FLEET-V2 §5.5）。承認されるまで worktree は作らない。
/// `tasks` は JSON の文字列のまま持つ（行の形は workspace が決める＝storage は中身を知らない）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptainProposalRecord {
    pub id: String,
    pub repository_id: String,
    /// 統合先（main の worktree）の root。承認時にここから worktree を切る。
    pub root: PathBuf,
    /// Captain が添えた分け方の理由。
    pub note: Option<String>,
    pub tasks: String,
    pub status: ProposalStatus,
    /// 裁きの結果（承認した行・外した行など。JSON）。
    pub outcome: Option<String>,
    pub created_at: i64,
    pub resolved_at: Option<i64>,
}

/// 承認した分解案の 1 行の実行の様子（FLEET-V2 §5.5・UX-CODE-REVIEW R09）。承認と同じトランザクションで
/// `Waiting` を置き、段ごとに書き進める。necoder が途中で落ちると `Waiting` / `Creating` のまま残る
/// （起動時に「中断した行」として戻す）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProposalRowStatus {
    /// 承認した。まだ何も作っていない。
    Waiting,
    /// 作っている途中（`step` の段）。
    Creating,
    /// 担当に委任文を渡し終えた。
    Succeeded,
    /// `step` の段で作れなかった（`reason`）。その段からやり直せる。
    Failed,
    /// 人がやめた（記録を閉じた）。
    Discarded,
}

impl ProposalRowStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Creating => "creating",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Discarded => "discarded",
        }
    }

    pub fn from_str(value: &str) -> Option<Self> {
        match value {
            "waiting" => Some(Self::Waiting),
            "creating" => Some(Self::Creating),
            "succeeded" => Some(Self::Succeeded),
            "failed" => Some(Self::Failed),
            "discarded" => Some(Self::Discarded),
            _ => None,
        }
    }

    /// まだ終わっていない（起動時に戻す・再開できる）。
    pub fn is_open(self) -> bool {
        matches!(self, Self::Waiting | Self::Creating | Self::Failed)
    }
}

/// 分解案の行の段（宣言順に進む）。`Creating` / `Failed` の行では**次にやる段**（失敗した段）。
/// 段の前に書くので、落ちたらその段をやり直す。やり直しは既にある物を使う（同じ行で 2 本作らない）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProposalRowStep {
    /// ブランチと worktree（名前と場所は作る前に `branch` / `target` へ書く）。
    Worktree,
    /// `task_shared` のリンク・`.worktreeinclude`・準備スクリプト。
    Setup,
    /// レールに開いて台帳に載せる（Task の id は登録と同じトランザクションで書く）。
    Register,
    /// 担当のスレッドを起こす。
    Spawn,
    /// 委任文を送る。
    Send,
}

impl ProposalRowStep {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Worktree => "worktree",
            Self::Setup => "setup",
            Self::Register => "register",
            Self::Spawn => "spawn",
            Self::Send => "send",
        }
    }

    pub fn from_str(value: &str) -> Option<Self> {
        match value {
            "worktree" => Some(Self::Worktree),
            "setup" => Some(Self::Setup),
            "register" => Some(Self::Register),
            "spawn" => Some(Self::Spawn),
            "send" => Some(Self::Send),
            _ => None,
        }
    }
}

/// 分解案の 1 行の実行記録（DB `captain_proposal_rows`・鍵は案の id + 行の番号）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposalRowRecord {
    pub proposal_id: String,
    /// 案の `tasks` の中の位置（0 始まり）。
    pub row: usize,
    pub status: ProposalRowStatus,
    pub step: ProposalRowStep,
    /// 決めたブランチ名と worktree の場所。worktree を作る**前**に書く（再開で同じ名前を使う）。
    pub branch: Option<String>,
    pub target: Option<PathBuf>,
    /// 登録した Task の id（登録と同じトランザクションで書く）。
    pub task_id: Option<String>,
    /// 失敗の理由。`Creating` で `Register` の段なら、準備が失敗した理由（登録した後に依頼を控える）。
    pub reason: Option<String>,
    pub updated_at: i64,
}

impl ProposalRowRecord {
    /// 承認した直後の行（まだ何も作っていない）。
    pub fn waiting(proposal_id: &str, row: usize) -> Self {
        Self {
            proposal_id: proposal_id.to_string(),
            row,
            status: ProposalRowStatus::Waiting,
            step: ProposalRowStep::Worktree,
            branch: None,
            target: None,
            task_id: None,
            reason: None,
            updated_at: 0,
        }
    }
}

/// 起動時に戻す行（[`Storage::load_open_proposal_rows`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenProposalRow {
    pub record: ProposalRowRecord,
    /// 行の案（行の中身 = `tasks` の JSON と、統合先のリポジトリ）。
    pub proposal: CaptainProposalRecord,
    /// 行が登録した Task の今の phase（未登録・台帳に無ければ `None`）。
    pub task_phase: Option<TaskPhase>,
}

/// 既定の DB パス。置き場の決定は `paths` crate に集約している（WINDOWS-PORT.md §D1）。
/// Windows では Roaming ではなく Local（数百 MB になりうるため）。
pub fn default_db_path() -> Option<PathBuf> {
    paths::db_file()
}

/// 既定の blob ディレクトリ（checkpoint の content-addressed 本体・M12-2）。
pub fn default_blobs_dir() -> Option<PathBuf> {
    paths::blobs_dir()
}

/// 内容を SHA-256 で blob へ書く（既にあれば書かない = 重複排除）。hash（hex）を返す。
fn write_blob(blobs_dir: &Path, content: &str) -> Result<String> {
    let hash = sha256_hex(content.as_bytes());
    let dir = blobs_dir.join(&hash[..2]);
    let path = dir.join(&hash);
    if !path.exists() {
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("blob ディレクトリを作れない: {}", dir.display()))?;
        // 一時ファイル → rename（書きかけ blob を残さない）。
        let temp = dir.join(format!("{hash}.tmp"));
        std::fs::write(&temp, content).with_context(|| format!("blob の書き込みに失敗: {hash}"))?;
        std::fs::rename(&temp, &path).with_context(|| format!("blob の確定に失敗: {hash}"))?;
    }
    Ok(hash)
}

fn read_blob(blobs_dir: &Path, hash: &str) -> Result<String> {
    let path = blobs_dir.join(&hash[..2]).join(hash);
    std::fs::read_to_string(&path).with_context(|| format!("blob が読めない: {hash}"))
}

/// 依存なしの SHA-256（FIPS 180-4 素直実装）。checkpoint の content-address 用。
fn sha256_hex(bytes: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut message = bytes.to_vec();
    let bit_len = (bytes.len() as u64).wrapping_mul(8);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in message.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    h.iter().map(|word| format!("{word:08x}")).collect()
}

impl Storage {
    /// DB を開く（無ければ作成・スキーマ初期化込み）。ワーカースレッドを 1 本起動する。
    pub fn open(path: &Path) -> Result<Storage> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("DB ディレクトリを作れない: {}", parent.display()))?;
        }
        let path = path.to_path_buf();
        let (sender, receiver) = mpsc::channel::<Job>();
        let (ready_sender, ready_receiver) = mpsc::channel::<Result<()>>();
        std::thread::Builder::new()
            .name("necoder-storage".into())
            .spawn(move || {
                let opened = futures::executor::block_on(async {
                    let db = turso::Builder::new_local(path.to_string_lossy().as_ref())
                        .build()
                        .await
                        .with_context(|| format!("DB を開けない: {}", path.display()))?;
                    let conn = db.connect().context("DB 接続に失敗")?;
                    initialize_schema(&conn).await?;
                    Ok::<turso::Connection, anyhow::Error>(conn)
                });
                let conn = match opened {
                    Ok(conn) => {
                        let _ = ready_sender.send(Ok(()));
                        conn
                    }
                    Err(error) => {
                        let _ = ready_sender.send(Err(error));
                        return;
                    }
                };
                // ジョブループ（送信側が全て drop されたら終了）。
                while let Ok(job) = receiver.recv() {
                    job(&conn);
                }
            })
            .context("storage ワーカースレッドを起動できない")?;
        ready_receiver
            .recv()
            .context("storage ワーカーが応答しない")??;
        Ok(Storage { sender })
    }

    /// ジョブをワーカーで実行して結果を待つ（ブロッキング。background executor から呼ぶ）。
    fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce(&turso::Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (sender, receiver) = mpsc::channel();
        self.sender
            .send(Box::new(move |conn| {
                let _ = sender.send(job(conn));
            }))
            .ok()
            .context("storage ワーカーが停止している")?;
        receiver.recv().context("storage ワーカーが応答しない")?
    }

    // ── hot exit（M10・dirty バッファのスナップショット） ──

    /// dirty バッファのスナップショットを upsert する。`scope` は host 識別子
    /// （local = "local" / remote = SSH URI 等）。local と remote の同一絶対パスを分ける（M13）。
    pub fn save_hot_exit(&self, scope: &str, path: &Path, content: &str) -> Result<()> {
        let scope = scope.to_string();
        let path = path.to_string_lossy().to_string();
        let content = content.to_string();
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "INSERT INTO hot_exit (scope, path, content, saved_at) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(scope, path) DO UPDATE SET content = ?3, saved_at = ?4",
                    (scope.as_str(), path.as_str(), content.as_str(), now),
                )
                .await
                .context("hot_exit の書き込みに失敗")?;
                Ok(())
            })
        })
    }

    /// スナップショットを 1 件消す（保存された・タブを閉じた・clean になった）。
    pub fn remove_hot_exit(&self, scope: &str, path: &Path) -> Result<()> {
        let scope = scope.to_string();
        let path = path.to_string_lossy().to_string();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "DELETE FROM hot_exit WHERE scope = ?1 AND path = ?2",
                    (scope.as_str(), path.as_str()),
                )
                .await
                .context("hot_exit の削除に失敗")?;
                Ok(())
            })
        })
    }

    /// 全スナップショットを読む（起動時の復元提案用）。`(scope, path, content)` を返す。
    pub fn load_hot_exit_all(&self) -> Result<Vec<(String, PathBuf, String)>> {
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT scope, path, content FROM hot_exit ORDER BY scope, path",
                        (),
                    )
                    .await
                    .context("hot_exit の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows.next().await.context("hot_exit の行取得に失敗")? {
                    let scope: String = row
                        .get_value(0)?
                        .as_text()
                        .context("scope が文字列でない")?
                        .clone();
                    let path: String = row
                        .get_value(1)?
                        .as_text()
                        .context("path が文字列でない")?
                        .clone();
                    let content: String = row
                        .get_value(2)?
                        .as_text()
                        .context("content が文字列でない")?
                        .clone();
                    result.push((scope, PathBuf::from(path), content));
                }
                Ok(result)
            })
        })
    }

    /// 全スナップショットを破棄する（正常終了・復元の「破棄」）。
    pub fn clear_hot_exit(&self) -> Result<()> {
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute("DELETE FROM hot_exit", ())
                    .await
                    .context("hot_exit のクリアに失敗")?;
                Ok(())
            })
        })
    }

    // ── Fleet TaskSpace（M14・worktree-native orchestration） ──

    /// TaskSpace を作成または更新する。`created_at` は初回値を保持し、それ以外は最新 snapshot へ置換する。
    pub fn upsert_task_space(&self, task: &TaskSpaceRecord) -> Result<()> {
        let task = task.clone();
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async { upsert_task_space_on(conn, &task, now).await })
        })
    }

    /// 全 TaskSpace を更新時刻順で返す。workspace が開いていない Task も orchestration 台帳には残る。
    pub fn load_task_spaces(&self) -> Result<Vec<TaskSpaceRecord>> {
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT id, repository_id, root, branch, title, phase, base_oid, head_oid,
                                result_summary, created_at, updated_at
                         FROM task_spaces ORDER BY updated_at DESC",
                        (),
                    )
                    .await
                    .context("task_spaces の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows.next().await.context("task_spaces 行の取得に失敗")?
                {
                    let (kind, phase) = TaskSpaceRecord::parse_phase_column(
                        row.get_value(5)?.as_text().context("task phase")?,
                    );
                    result.push(TaskSpaceRecord {
                        id: row.get_value(0)?.as_text().context("task id")?.clone(),
                        repository_id: row
                            .get_value(1)?
                            .as_text()
                            .context("repository id")?
                            .clone(),
                        root: PathBuf::from(row.get_value(2)?.as_text().context("task root")?),
                        branch: row.get_value(3)?.as_text().cloned(),
                        title: row.get_value(4)?.as_text().context("task title")?.clone(),
                        kind,
                        phase,
                        base_oid: row.get_value(6)?.as_text().cloned(),
                        head_oid: row.get_value(7)?.as_text().cloned(),
                        result_summary: row.get_value(8)?.as_text().cloned(),
                        depends_on: Vec::new(),
                        parent: None,
                        created_at: *row.get_value(9)?.as_integer().context("task created_at")?,
                        updated_at: *row.get_value(10)?.as_integer().context("task updated_at")?,
                    });
                }
                // 依存（task_deps）をメモリで結合（P6）。
                let mut deps = conn
                    .query(
                        "SELECT task_id, depends_on FROM task_deps ORDER BY task_id",
                        (),
                    )
                    .await
                    .context("task_deps の読み出しに失敗")?;
                while let Some(row) = deps.next().await.context("task_deps 行の取得に失敗")?
                {
                    let task_id = row.get_value(0)?.as_text().context("dep task")?.clone();
                    let depends_on = row.get_value(1)?.as_text().context("dep on")?.clone();
                    if let Some(record) = result.iter_mut().find(|record| record.id == task_id) {
                        record.depends_on.push(depends_on);
                    }
                }
                // 親子（task_parents）も同じくメモリで結合（O21・A07）。
                let mut parents = conn
                    .query("SELECT task_id, parent_id FROM task_parents", ())
                    .await
                    .context("task_parents の読み出しに失敗")?;
                while let Some(row) = parents
                    .next()
                    .await
                    .context("task_parents 行の取得に失敗")?
                {
                    let task_id = row.get_value(0)?.as_text().context("parent task")?.clone();
                    let parent = row.get_value(1)?.as_text().context("parent id")?.clone();
                    if let Some(record) = result.iter_mut().find(|record| record.id == task_id) {
                        record.parent = Some(parent);
                    }
                }
                Ok(result)
            })
        })
    }

    /// Task の phase 遷移を確定する**唯一の**入口（FLEET-CONTROL-PLAN P0）。
    /// GUI の `transition_task_space` も CLI/MCP の `update_task` もここを通る。
    /// snapshot 置換（upsert）と `task_events` への `phase_changed` 追記を同一 transaction で行う。
    pub fn commit_task_transition(&self, task: &TaskSpaceRecord, payload: &str) -> Result<()> {
        anyhow::ensure!(
            task.kind == SpaceKind::Task,
            "IntegrationSpace は phase 遷移しない: {}",
            task.id
        );
        let task = task.clone();
        let payload = payload.to_string();
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute("BEGIN", ())
                    .await
                    .context("task transition begin")?;
                let outcome = async {
                    upsert_task_space_on(conn, &task, now).await?;
                    conn.execute(
                        "INSERT INTO task_events (task_id, kind, payload, created_at)
                         VALUES (?1, 'phase_changed', ?2, ?3)",
                        (task.id.as_str(), payload.as_str(), now),
                    )
                    .await
                    .context("task event の追記に失敗")?;
                    Ok::<(), anyhow::Error>(())
                }
                .await;
                match outcome {
                    Ok(()) => {
                        conn.execute("COMMIT", ())
                            .await
                            .context("task transition commit")?;
                        Ok(())
                    }
                    Err(error) => {
                        let _ = conn.execute("ROLLBACK", ()).await;
                        Err(error)
                    }
                }
            })
        })
    }

    /// Task の依存を全量置換する（P6）。空 Vec = 依存なし。
    pub fn set_task_depends(&self, task_id: &str, depends_on: &[String]) -> Result<()> {
        let task_id = task_id.to_string();
        let depends_on = depends_on.to_vec();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "DELETE FROM task_deps WHERE task_id = ?1",
                    (task_id.as_str(),),
                )
                .await
                .context("task_deps の削除に失敗")?;
                for dep in &depends_on {
                    conn.execute(
                        "INSERT OR IGNORE INTO task_deps (task_id, depends_on) VALUES (?1, ?2)",
                        (task_id.as_str(), dep.as_str()),
                    )
                    .await
                    .context("task_deps の追加に失敗")?;
                }
                Ok(())
            })
        })
    }

    /// Task の親を置く / 外す（O21・A07）。`None` = 親なし（親の Task を消しても子は残るので、
    /// 呼び手が外す時だけ使う）。
    pub fn set_task_parent(&self, task_id: &str, parent: Option<&str>) -> Result<()> {
        let task_id = task_id.to_string();
        let parent = parent.map(str::to_string);
        self.run(move |conn| {
            futures::executor::block_on(async {
                match &parent {
                    Some(parent) => conn
                        .execute(
                            "INSERT INTO task_parents (task_id, parent_id) VALUES (?1, ?2)
                             ON CONFLICT(task_id) DO UPDATE SET parent_id = ?2",
                            (task_id.as_str(), parent.as_str()),
                        )
                        .await
                        .context("task_parents の書き込みに失敗")?,
                    None => conn
                        .execute(
                            "DELETE FROM task_parents WHERE task_id = ?1",
                            (task_id.as_str(),),
                        )
                        .await
                        .context("task_parents の削除に失敗")?,
                };
                Ok(())
            })
        })
    }

    pub fn append_task_event(&self, task_id: &str, kind: &str, payload: &str) -> Result<i64> {
        let (task_id, kind, payload) = (task_id.to_string(), kind.to_string(), payload.to_string());
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "INSERT INTO task_events (task_id, kind, payload, created_at)
                     VALUES (?1, ?2, ?3, ?4)",
                    (task_id.as_str(), kind.as_str(), payload.as_str(), now),
                )
                .await
                .context("task event の追記に失敗")?;
                let mut rows = conn
                    .query("SELECT last_insert_rowid()", ())
                    .await
                    .context("task event id の取得に失敗")?;
                match rows.next().await.context("task event id 行の取得に失敗")? {
                    Some(row) => Ok(*row.get_value(0)?.as_integer().context("task event id")?),
                    None => anyhow::bail!("task event id が返らない"),
                }
            })
        })
    }

    /// 全 Task 横断で `since_id` より新しいイベントを古い順に返す（`fleet events` の差分読み・P5）。
    /// 監督や CLI が「前回どこまで読んだか」を id で覚えて差分だけ受け取る。
    pub fn load_task_events_since(
        &self,
        since_id: i64,
        limit: i64,
    ) -> Result<Vec<TaskEventRecord>> {
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT id, task_id, kind, payload, created_at
                         FROM task_events WHERE id > ?1 ORDER BY id ASC LIMIT ?2",
                        (since_id, limit),
                    )
                    .await
                    .context("task_events（差分）の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows.next().await.context("task_events 行の取得に失敗")?
                {
                    result.push(TaskEventRecord {
                        id: *row.get_value(0)?.as_integer().context("event id")?,
                        task_id: row.get_value(1)?.as_text().context("event task")?.clone(),
                        kind: row.get_value(2)?.as_text().context("event kind")?.clone(),
                        payload: row
                            .get_value(3)?
                            .as_text()
                            .context("event payload")?
                            .clone(),
                        created_at: *row.get_value(4)?.as_integer().context("event created_at")?,
                    });
                }
                Ok(result)
            })
        })
    }

    /// 全 Task 横断の直近イベント（新しい順・ニュースフィードの起動時 backfill・P2）。
    pub fn load_recent_task_events(&self, limit: i64) -> Result<Vec<TaskEventRecord>> {
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT id, task_id, kind, payload, created_at
                         FROM task_events ORDER BY id DESC LIMIT ?1",
                        (limit,),
                    )
                    .await
                    .context("task_events（横断）の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows.next().await.context("task_events 行の取得に失敗")?
                {
                    result.push(TaskEventRecord {
                        id: *row.get_value(0)?.as_integer().context("event id")?,
                        task_id: row.get_value(1)?.as_text().context("event task")?.clone(),
                        kind: row.get_value(2)?.as_text().context("event kind")?.clone(),
                        payload: row
                            .get_value(3)?
                            .as_text()
                            .context("event payload")?
                            .clone(),
                        created_at: *row.get_value(4)?.as_integer().context("event created_at")?,
                    });
                }
                Ok(result)
            })
        })
    }

    pub fn load_task_events(&self, task_id: &str) -> Result<Vec<TaskEventRecord>> {
        let task_id = task_id.to_string();
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT id, task_id, kind, payload, created_at
                         FROM task_events WHERE task_id = ?1 ORDER BY id ASC",
                        (task_id.as_str(),),
                    )
                    .await
                    .context("task_events の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows.next().await.context("task_events 行の取得に失敗")?
                {
                    result.push(TaskEventRecord {
                        id: *row.get_value(0)?.as_integer().context("event id")?,
                        task_id: row.get_value(1)?.as_text().context("event task")?.clone(),
                        kind: row.get_value(2)?.as_text().context("event kind")?.clone(),
                        payload: row
                            .get_value(3)?
                            .as_text()
                            .context("event payload")?
                            .clone(),
                        created_at: *row.get_value(4)?.as_integer().context("event created_at")?,
                    });
                }
                Ok(result)
            })
        })
    }

    // ── Captain の読んだ位置と分解案（FLEET-V2 §5.3 / §5.5） ──

    /// 台帳の末尾の通し番号（空なら 0）。初めて任命されたリポジトリの読んだ位置をここから始める
    /// （過去の全履歴を Captain へ流さない）。
    pub fn latest_task_event_id(&self) -> Result<i64> {
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query("SELECT MAX(id) FROM task_events", ())
                    .await
                    .context("task_events の末尾の読み出しに失敗")?;
                match rows
                    .next()
                    .await
                    .context("task_events 末尾行の取得に失敗")?
                {
                    Some(row) => Ok(row.get_value(0)?.as_integer().copied().unwrap_or(0)),
                    None => Ok(0),
                }
            })
        })
    }

    /// Captain がこのリポジトリの台帳をどこまで読んだか。`None` = まだ一度も読んでいない。
    pub fn load_captain_cursor(&self, repository_id: &str) -> Result<Option<i64>> {
        let repository_id = repository_id.to_string();
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT last_event_id FROM captain_cursors WHERE repository_id = ?1",
                        (repository_id.as_str(),),
                    )
                    .await
                    .context("captain_cursors の読み出しに失敗")?;
                match rows
                    .next()
                    .await
                    .context("captain_cursors 行の取得に失敗")?
                {
                    Some(row) => Ok(Some(
                        *row.get_value(0)?.as_integer().context("last_event_id")?,
                    )),
                    None => Ok(None),
                }
            })
        })
    }

    /// 読んだ位置を進める。**戻さない**（遅れて届いた古い確定で位置が巻き戻ると、同じ出来事を
    /// 二度渡すことになる）。
    pub fn save_captain_cursor(&self, repository_id: &str, last_event_id: i64) -> Result<()> {
        let repository_id = repository_id.to_string();
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                let current = {
                    let mut rows = conn
                        .query(
                            "SELECT last_event_id FROM captain_cursors WHERE repository_id = ?1",
                            (repository_id.as_str(),),
                        )
                        .await
                        .context("captain_cursors の読み出しに失敗")?;
                    match rows.next().await.context("captain_cursors 行の取得に失敗")? {
                        Some(row) => row.get_value(0)?.as_integer().copied(),
                        None => None,
                    }
                };
                if current.is_some_and(|current| current >= last_event_id) {
                    return Ok(());
                }
                conn.execute(
                    "INSERT OR REPLACE INTO captain_cursors (repository_id, last_event_id, updated_at)
                     VALUES (?1, ?2, ?3)",
                    (repository_id.as_str(), last_event_id, now),
                )
                .await
                .context("captain_cursors の保存に失敗")?;
                Ok(())
            })
        })
    }

    /// このリポジトリの Task と分解案に付いた出来事のうち、`since_id` より新しいものを古い順で返す。
    /// Captain の wake が 1 通にまとめる素材（どの種類を渡すかは呼び手が決める）。`cap` は読みすぎ防止。
    pub fn load_repository_events_since(
        &self,
        repository_id: &str,
        since_id: i64,
        cap: i64,
    ) -> Result<Vec<RepositoryEvent>> {
        let repository_id = repository_id.to_string();
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT task_events.id, task_events.task_id, task_events.kind,
                                task_events.payload, task_events.created_at, task_spaces.title
                         FROM task_events
                         LEFT JOIN task_spaces ON task_spaces.id = task_events.task_id
                         LEFT JOIN captain_proposals ON captain_proposals.id = task_events.task_id
                         WHERE task_events.id > ?2
                           AND (task_spaces.repository_id = ?1 OR captain_proposals.repository_id = ?1)
                         ORDER BY task_events.id ASC LIMIT ?3",
                        (repository_id.as_str(), since_id, cap),
                    )
                    .await
                    .context("リポジトリの台帳差分の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows.next().await.context("task_events 行の取得に失敗")?
                {
                    result.push(RepositoryEvent {
                        event: TaskEventRecord {
                            id: *row.get_value(0)?.as_integer().context("event id")?,
                            task_id: row.get_value(1)?.as_text().context("event task")?.clone(),
                            kind: row.get_value(2)?.as_text().context("event kind")?.clone(),
                            payload: row
                                .get_value(3)?
                                .as_text()
                                .context("event payload")?
                                .clone(),
                            created_at: *row
                                .get_value(4)?
                                .as_integer()
                                .context("event created_at")?,
                        },
                        title: row.get_value(5)?.as_text().cloned(),
                    });
                }
                Ok(result)
            })
        })
    }

    /// 分解案を保存し、台帳に `captain_proposed` を積む（1 トランザクション）。
    pub fn insert_captain_proposal(&self, proposal: &CaptainProposalRecord) -> Result<()> {
        let proposal = proposal.clone();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute("BEGIN", ()).await.context("proposal begin")?;
                let outcome = async {
                    conn.execute(
                        "INSERT INTO captain_proposals
                         (id, repository_id, root, note, tasks, status, outcome, created_at, resolved_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, NULL)",
                        (
                            proposal.id.as_str(),
                            proposal.repository_id.as_str(),
                            proposal.root.to_string_lossy().as_ref(),
                            proposal.note.as_deref(),
                            proposal.tasks.as_str(),
                            proposal.status.as_str(),
                            proposal.created_at,
                        ),
                    )
                    .await
                    .context("captain_proposals の追加に失敗")?;
                    conn.execute(
                        "INSERT INTO task_events (task_id, kind, payload, created_at)
                         VALUES (?1, 'captain_proposed', ?2, ?3)",
                        (
                            proposal.id.as_str(),
                            proposal.tasks.as_str(),
                            proposal.created_at,
                        ),
                    )
                    .await
                    .context("captain_proposed の追記に失敗")?;
                    Ok::<(), anyhow::Error>(())
                }
                .await;
                finish_transaction(conn, outcome).await
            })
        })
    }

    /// まだ裁いていない分解案（古い順）。起動時に要対応へ戻す。
    pub fn load_pending_captain_proposals(&self) -> Result<Vec<CaptainProposalRecord>> {
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT id, repository_id, root, note, tasks, status, outcome, created_at, resolved_at
                         FROM captain_proposals WHERE status = 'pending' ORDER BY created_at ASC",
                        (),
                    )
                    .await
                    .context("captain_proposals の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows.next().await.context("captain_proposals 行の取得に失敗")?
                {
                    let status = row.get_value(5)?.as_text().context("status")?.clone();
                    result.push(CaptainProposalRecord {
                        id: row.get_value(0)?.as_text().context("id")?.clone(),
                        repository_id: row.get_value(1)?.as_text().context("repository_id")?.clone(),
                        root: PathBuf::from(row.get_value(2)?.as_text().context("root")?),
                        note: row.get_value(3)?.as_text().cloned(),
                        tasks: row.get_value(4)?.as_text().context("tasks")?.clone(),
                        status: ProposalStatus::from_str(&status).context("status の値")?,
                        outcome: row.get_value(6)?.as_text().cloned(),
                        created_at: *row.get_value(7)?.as_integer().context("created_at")?,
                        resolved_at: row.get_value(8)?.as_integer().copied(),
                    });
                }
                Ok(result)
            })
        })
    }

    /// 分解案を裁く（承認 / 却下）。台帳に `proposal_approved` / `proposal_rejected` を積み、その通し番号を返す。
    /// 裁き済みの案をもう一度裁こうとしたらエラー（カードの二度押し・別窓との競合で二重に worktree を切らない）。
    /// 承認なら、切る行（`rows` = 案の `tasks` の中の位置）の実行記録を**同じトランザクションで**待機として置く
    /// （承認を確定した直後に落ちても、切る行が記録に残る・R09）。
    pub fn resolve_captain_proposal(
        &self,
        id: &str,
        status: ProposalStatus,
        outcome: &str,
        rows: &[usize],
    ) -> Result<i64> {
        anyhow::ensure!(status != ProposalStatus::Pending, "pending へは戻せない");
        anyhow::ensure!(
            status == ProposalStatus::Approved || rows.is_empty(),
            "却下した案に切る行は無い"
        );
        let (id, outcome) = (id.to_string(), outcome.to_string());
        let rows = rows.to_vec();
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute("BEGIN", ())
                    .await
                    .context("proposal resolve begin")?;
                let result = async {
                    let pending = {
                        let mut rows = conn
                            .query(
                                "SELECT status FROM captain_proposals WHERE id = ?1",
                                (id.as_str(),),
                            )
                            .await
                            .context("captain_proposals の読み出しに失敗")?;
                        match rows
                            .next()
                            .await
                            .context("captain_proposals 行の取得に失敗")?
                        {
                            Some(row) => {
                                row.get_value(0)?.as_text().map(String::as_str)
                                    == Some(ProposalStatus::Pending.as_str())
                            }
                            None => {
                                return Err(anyhow::Error::new(ProposalNotPending {
                                    id: id.clone(),
                                    missing: true,
                                }))
                            }
                        }
                    };
                    if !pending {
                        return Err(anyhow::Error::new(ProposalNotPending {
                            id: id.clone(),
                            missing: false,
                        }));
                    }
                    conn.execute(
                        "UPDATE captain_proposals SET status = ?2, outcome = ?3, resolved_at = ?4
                         WHERE id = ?1",
                        (id.as_str(), status.as_str(), outcome.as_str(), now),
                    )
                    .await
                    .context("captain_proposals の更新に失敗")?;
                    for row in &rows {
                        let row = i64::try_from(*row).context("行の番号")?;
                        conn.execute(
                            "INSERT INTO captain_proposal_rows
                             (proposal_id, row_index, status, step, branch, target, task_id, reason, updated_at)
                             VALUES (?1, ?2, ?3, ?4, NULL, NULL, NULL, NULL, ?5)",
                            (
                                id.as_str(),
                                row,
                                ProposalRowStatus::Waiting.as_str(),
                                ProposalRowStep::Worktree.as_str(),
                                now,
                            ),
                        )
                        .await
                        .context("captain_proposal_rows の追加に失敗")?;
                    }
                    let kind = match status {
                        ProposalStatus::Approved => "proposal_approved",
                        _ => "proposal_rejected",
                    };
                    conn.execute(
                        "INSERT INTO task_events (task_id, kind, payload, created_at)
                         VALUES (?1, ?2, ?3, ?4)",
                        (id.as_str(), kind, outcome.as_str(), now),
                    )
                    .await
                    .context("分解案の裁きの追記に失敗")?;
                    let mut rows = conn
                        .query("SELECT last_insert_rowid()", ())
                        .await
                        .context("task event id の取得に失敗")?;
                    match rows.next().await.context("task event id 行の取得に失敗")? {
                        Some(row) => {
                            Ok(*row.get_value(0)?.as_integer().context("task event id")?)
                        }
                        None => anyhow::bail!("task event id が返らない"),
                    }
                }
                .await;
                finish_transaction(conn, result).await
            })
        })
    }

    /// ある種類の出来事を持つ Task の id（重複なし）。`captain_task` = 分解案の承認で作られた Task（`⚑` 帰属）。
    pub fn load_task_ids_with_event(&self, kind: &str) -> Result<Vec<String>> {
        let kind = kind.to_string();
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT DISTINCT task_id FROM task_events WHERE kind = ?1",
                        (kind.as_str(),),
                    )
                    .await
                    .context("task_events（種類別）の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows.next().await.context("task_events 行の取得に失敗")?
                {
                    result.push(row.get_value(0)?.as_text().context("task_id")?.clone());
                }
                Ok(result)
            })
        })
    }

    // ── 分解案の行の実行記録（FLEET-V2 §5.5・UX-CODE-REVIEW R09） ──

    /// 行の今の記録。無ければ `None`。再開の直前に読み直す（別の窓が先に進めた・閉じた行を、起動時の
    /// 写しのまま動かさない）。
    pub fn load_proposal_row(
        &self,
        proposal_id: &str,
        row: usize,
    ) -> Result<Option<ProposalRowRecord>> {
        let proposal_id = proposal_id.to_string();
        let row = i64::try_from(row).context("行の番号")?;
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        &format!(
                            "SELECT {PROPOSAL_ROW_COLUMNS} FROM captain_proposal_rows
                             WHERE proposal_id = ?1 AND row_index = ?2"
                        ),
                        (proposal_id.as_str(), row),
                    )
                    .await
                    .context("captain_proposal_rows の読み出しに失敗")?;
                match rows
                    .next()
                    .await
                    .context("captain_proposal_rows 行の取得に失敗")?
                {
                    Some(row) => Ok(Some(proposal_row_from(&row, 0)?)),
                    None => Ok(None),
                }
            })
        })
    }

    /// 案の行の記録（行の番号の順）。
    pub fn load_proposal_rows(&self, proposal_id: &str) -> Result<Vec<ProposalRowRecord>> {
        let proposal_id = proposal_id.to_string();
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        &format!(
                            "SELECT {PROPOSAL_ROW_COLUMNS} FROM captain_proposal_rows
                             WHERE proposal_id = ?1 ORDER BY row_index ASC"
                        ),
                        (proposal_id.as_str(),),
                    )
                    .await
                    .context("captain_proposal_rows の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows
                    .next()
                    .await
                    .context("captain_proposal_rows 行の取得に失敗")?
                {
                    result.push(proposal_row_from(&row, 0)?);
                }
                Ok(result)
            })
        })
    }

    /// まだ終わっていない行（待機 / 作成中 / 失敗）を、その案と、登録した Task の phase と一緒に返す
    /// （案の古い順・行の番号の順）。起動時に「中断した行」としてサイドバーへ戻す。
    pub fn load_open_proposal_rows(&self) -> Result<Vec<OpenProposalRow>> {
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT r.proposal_id, r.row_index, r.status, r.step, r.branch, r.target,
                                r.task_id, r.reason, r.updated_at,
                                p.id, p.repository_id, p.root, p.note, p.tasks, p.status, p.outcome,
                                p.created_at, p.resolved_at,
                                t.phase
                         FROM captain_proposal_rows r
                         JOIN captain_proposals p ON p.id = r.proposal_id
                         LEFT JOIN task_spaces t ON t.id = r.task_id
                         WHERE r.status IN ('waiting', 'creating', 'failed')
                         ORDER BY p.created_at ASC, r.proposal_id ASC, r.row_index ASC",
                        (),
                    )
                    .await
                    .context("captain_proposal_rows（未完了）の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows
                    .next()
                    .await
                    .context("captain_proposal_rows 行の取得に失敗")?
                {
                    let record = proposal_row_from(&row, 0)?;
                    let status = row.get_value(14)?.as_text().context("status")?.clone();
                    let proposal = CaptainProposalRecord {
                        id: row.get_value(9)?.as_text().context("id")?.clone(),
                        repository_id: row
                            .get_value(10)?
                            .as_text()
                            .context("repository_id")?
                            .clone(),
                        root: PathBuf::from(row.get_value(11)?.as_text().context("root")?),
                        note: row.get_value(12)?.as_text().cloned(),
                        tasks: row.get_value(13)?.as_text().context("tasks")?.clone(),
                        status: ProposalStatus::from_str(&status).context("status の値")?,
                        outcome: row.get_value(15)?.as_text().cloned(),
                        created_at: *row.get_value(16)?.as_integer().context("created_at")?,
                        resolved_at: row.get_value(17)?.as_integer().copied(),
                    };
                    let task_phase = row
                        .get_value(18)?
                        .as_text()
                        .map(|phase| TaskSpaceRecord::parse_phase_column(phase).1);
                    result.push(OpenProposalRow {
                        record,
                        proposal,
                        task_phase,
                    });
                }
                Ok(result)
            })
        })
    }

    /// 行の記録を書き換える（段の前後で呼ぶ）。行が無ければエラー（承認の時に置いていない行は進めない）。
    pub fn save_proposal_row(&self, record: &ProposalRowRecord) -> Result<()> {
        let record = record.clone();
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async { save_proposal_row_on(conn, &record, now).await })
        })
    }

    /// 行をやめる（記録を閉じる）。**まだ終わっていない行だけ**を閉じ、閉じたかを返す（別の窓が先に作り終えた
    /// 行を、古い写しから「やめた」で上書きしない）。
    pub fn discard_proposal_row(&self, proposal_id: &str, row: usize) -> Result<bool> {
        let proposal_id = proposal_id.to_string();
        let row = i64::try_from(row).context("行の番号")?;
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                let changed = conn
                    .execute(
                        "UPDATE captain_proposal_rows SET status = 'discarded', updated_at = ?3
                         WHERE proposal_id = ?1 AND row_index = ?2
                           AND status IN ('waiting', 'creating', 'failed')",
                        (proposal_id.as_str(), row, now),
                    )
                    .await
                    .context("captain_proposal_rows を閉じられない")?;
                Ok(changed > 0)
            })
        })
    }

    /// 分解案の行から作った Task を台帳に載せる（**1 トランザクション**）: Task の snapshot・親（無ければ消す）・
    /// `phase_changed`（作った時の遷移）・`⚑` 帰属の出来事（`attribution_kind`）・行の記録（Task の id と次の段）。
    /// どれかだけが残ることは無いので、再開は「行に Task の id があるか」だけで登録をやり直すかを決められる
    /// （台帳の出来事を二重に積まない）。
    pub fn commit_proposal_row_task(
        &self,
        task: &TaskSpaceRecord,
        transition_payload: &str,
        attribution_kind: &str,
        attribution_payload: &str,
        row: &ProposalRowRecord,
    ) -> Result<()> {
        anyhow::ensure!(
            task.kind == SpaceKind::Task,
            "IntegrationSpace は分解案の行にしない: {}",
            task.id
        );
        let task = task.clone();
        let row = row.clone();
        let (transition_payload, attribution_kind, attribution_payload) = (
            transition_payload.to_string(),
            attribution_kind.to_string(),
            attribution_payload.to_string(),
        );
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute("BEGIN", ())
                    .await
                    .context("proposal row task begin")?;
                let outcome = async {
                    upsert_task_space_on(conn, &task, now).await?;
                    if task.parent.is_none() {
                        conn.execute(
                            "DELETE FROM task_parents WHERE task_id = ?1",
                            (task.id.as_str(),),
                        )
                        .await
                        .context("task_parents の削除に失敗")?;
                    }
                    conn.execute(
                        "INSERT INTO task_events (task_id, kind, payload, created_at)
                         VALUES (?1, 'phase_changed', ?2, ?3)",
                        (task.id.as_str(), transition_payload.as_str(), now),
                    )
                    .await
                    .context("task event の追記に失敗")?;
                    conn.execute(
                        "INSERT INTO task_events (task_id, kind, payload, created_at)
                         VALUES (?1, ?2, ?3, ?4)",
                        (
                            task.id.as_str(),
                            attribution_kind.as_str(),
                            attribution_payload.as_str(),
                            now,
                        ),
                    )
                    .await
                    .context("⚑ 帰属の追記に失敗")?;
                    save_proposal_row_on(conn, &row, now).await
                }
                .await;
                finish_transaction(conn, outcome).await
            })
        })
    }

    // ── スレッド永続化（M12-1・turn 毎 INSERT の追記型） ──

    /// スレッドのメタを upsert する（作成・改名・トークン累計の更新）。
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_thread(
        &self,
        id: &str,
        name: &str,
        color_index: i64,
        project: &str,
        branch: Option<&str>,
        agent: Option<&str>,
        model: Option<&str>,
        tokens_used: i64,
        tokens_limit: i64,
    ) -> Result<()> {
        let (id, name, project) = (id.to_string(), name.to_string(), project.to_string());
        let branch = branch.map(str::to_string);
        let agent = agent.map(str::to_string);
        let model = model.map(str::to_string);
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "INSERT INTO threads (id, name, color_index, project, branch, agent, model, tokens_used, tokens_limit, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)
                     ON CONFLICT(id) DO UPDATE SET
                        name = ?2, color_index = ?3, project = ?4, branch = ?5,
                        agent = ?6, model = ?7, tokens_used = ?8, tokens_limit = ?9, updated_at = ?10",
                    (
                        id.as_str(),
                        name.as_str(),
                        color_index,
                        project.as_str(),
                        branch.as_deref(),
                        agent.as_deref(),
                        model.as_deref(),
                        tokens_used,
                        tokens_limit,
                        now,
                    ),
                )
                .await
                .context("threads の upsert に失敗")?;
                Ok(())
            })
        })
    }

    /// turn を 1 行追記する（ストリーミング確定後に呼ぶ）。追記した行の id を返す
    /// （あとで中身を書き換える行＝走っている途中で保存したシェルの結果などに使う）。
    pub fn insert_turn(&self, thread_id: &str, role: &str, content: &str) -> Result<i64> {
        let (thread_id, role, content) =
            (thread_id.to_string(), role.to_string(), content.to_string());
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "INSERT INTO turns (thread_id, role, content, created_at) VALUES (?1, ?2, ?3, ?4)",
                    (thread_id.as_str(), role.as_str(), content.as_str(), now),
                )
                .await
                .context("turns の追記に失敗")?;
                let mut rows = conn
                    .query("SELECT last_insert_rowid()", ())
                    .await
                    .context("追記した turn の id を読めない")?;
                let row = rows
                    .next()
                    .await
                    .context("追記した turn の id を読めない")?
                    .context("last_insert_rowid の行が無い")?;
                Ok(*row.get_value(0)?.as_integer().context("turn の id")?)
            })
        })
    }

    /// Appends turns in order, in one transaction.
    pub fn insert_turns(&self, thread_id: &str, turns: Vec<(String, String)>) -> Result<()> {
        let thread_id = thread_id.to_string();
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute("BEGIN", ()).await.context("turns begin")?;
                let outcome = async {
                    for (role, content) in &turns {
                        conn.execute(
                            "INSERT INTO turns (thread_id, role, content, created_at) VALUES (?1, ?2, ?3, ?4)",
                            (thread_id.as_str(), role.as_str(), content.as_str(), now),
                        )
                        .await
                        .context("turns の追記に失敗")?;
                    }
                    Ok(())
                }
                .await;
                finish_transaction(conn, outcome).await
            })
        })
    }

    /// 追記済みの turn の中身を書き換える（`turn_id` は [`Self::insert_turn`] が返した id）。
    /// 走っている途中で保存したシェルの結果（`!`・#37）を、終わった時に最終の形へ直すのに使う。
    pub fn update_turn(&self, turn_id: i64, content: &str) -> Result<()> {
        let content = content.to_string();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "UPDATE turns SET content = ?1 WHERE id = ?2",
                    (content.as_str(), turn_id),
                )
                .await
                .context("turns の書き換えに失敗")?;
                Ok(())
            })
        })
    }

    /// スレッドが最後に使った ACP セッション id を記録する（`session/new` / `session/load` の直後）。
    /// 次にそのスレッドのエージェントを立ち上げ直すとき（SSH 切断後・再起動後）、エージェントが
    /// `loadSession` を広告していればこの id で会話を引き継ぐ（2026-09-08）。
    ///
    /// 前の id と違えば、前の id は「このスレッドの過去の会話」として残す（O15・[`Self::load_known_sessions`]）。
    pub fn set_thread_session(&self, thread_id: &str, acp_session: &str) -> Result<()> {
        let (thread_id, acp_session) = (thread_id.to_string(), acp_session.to_string());
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "INSERT OR IGNORE INTO thread_past_sessions (acp_session, thread_id, retired_at)
                     SELECT acp_session, thread_id, ?3 FROM thread_sessions
                     WHERE thread_id = ?1 AND acp_session != ?2",
                    (thread_id.as_str(), acp_session.as_str(), now),
                )
                .await
                .context("thread_past_sessions への退避に失敗")?;
                conn.execute(
                    "INSERT INTO thread_sessions (thread_id, acp_session, updated_at)
                     VALUES (?1, ?2, ?3)
                     ON CONFLICT(thread_id) DO UPDATE SET acp_session = ?2, updated_at = ?3",
                    (thread_id.as_str(), acp_session.as_str(), now),
                )
                .await
                .context("thread_sessions の upsert に失敗")?;
                Ok(())
            })
        })
    }

    /// スレッドの ACP セッション id を忘れる（O15「新しいセッションで続ける」・Captain の会話の交代
    /// FLEET-V2 §5.6）。次にこのスレッドのエージェントを立ち上げるとき、前の会話を `session/load` せず
    /// `session/new` から始める。
    /// 忘れた id は「このスレッドの過去の会話」として残す（本文は transcript に在る＝履歴ビューで
    /// エージェントの一覧に重ねて出さない）。
    pub fn clear_thread_session(&self, thread_id: &str) -> Result<()> {
        let thread_id = thread_id.to_string();
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "INSERT OR IGNORE INTO thread_past_sessions (acp_session, thread_id, retired_at)
                     SELECT acp_session, thread_id, ?2 FROM thread_sessions WHERE thread_id = ?1",
                    (thread_id.as_str(), now),
                )
                .await
                .context("thread_past_sessions への退避に失敗")?;
                conn.execute(
                    "DELETE FROM thread_sessions WHERE thread_id = ?1",
                    (thread_id.as_str(),),
                )
                .await
                .context("thread_sessions の削除に失敗")?;
                Ok(())
            })
        })
    }

    /// necoder のスレッドが握っている ACP セッション id の全部（O15）。いまの会話と、新しいセッションで
    /// 続けた・引き継げずに替わった前の会話の両方。スレッドの行が在るものだけ（行の無い id は、開いて
    /// すぐ閉じた等で本体が残っていない）。履歴ビューで「エージェントの過去の会話」から necoder に
    /// 既にある会話を除くのに使う。
    pub fn load_known_sessions(&self) -> Result<Vec<String>> {
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT thread_sessions.acp_session FROM thread_sessions
                         JOIN threads ON threads.id = thread_sessions.thread_id
                         UNION
                         SELECT thread_past_sessions.acp_session FROM thread_past_sessions
                         JOIN threads ON threads.id = thread_past_sessions.thread_id",
                        (),
                    )
                    .await
                    .context("thread_sessions の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows
                    .next()
                    .await
                    .context("thread_sessions 行の取得に失敗")?
                {
                    result.push(row.get_value(0)?.as_text().context("acp_session")?.clone());
                }
                Ok(result)
            })
        })
    }

    /// 全スレッドの ACP セッション id（thread_id → acp_session）。起動時の復元で一括で読む。
    pub fn load_thread_sessions(&self) -> Result<Vec<(String, String)>> {
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query("SELECT thread_id, acp_session FROM thread_sessions", ())
                    .await
                    .context("thread_sessions の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows
                    .next()
                    .await
                    .context("thread_sessions 行の取得に失敗")?
                {
                    let thread_id = row.get_value(0)?.as_text().context("thread_id")?.clone();
                    let acp_session = row.get_value(1)?.as_text().context("acp_session")?.clone();
                    result.push((thread_id, acp_session));
                }
                Ok(result)
            })
        })
    }

    /// スレッド名が**人の手で**付けられたかの印を書く（O2）。`custom = false` で印を外す。
    /// エージェントが送ってくる会話名（ACP `SessionInfoUpdate.title`）は、印のあるスレッドの名前を
    /// 上書きしない。印は再起動をまたいで残す（残さないと、再開した会話の名前でタブ名が戻る）。
    pub fn set_thread_name_custom(&self, thread_id: &str, custom: bool) -> Result<()> {
        let thread_id = thread_id.to_string();
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                if custom {
                    conn.execute(
                        "INSERT INTO thread_custom_names (thread_id, updated_at) VALUES (?1, ?2)
                         ON CONFLICT(thread_id) DO UPDATE SET updated_at = ?2",
                        (thread_id.as_str(), now),
                    )
                    .await
                    .context("thread_custom_names の upsert に失敗")?;
                } else {
                    conn.execute(
                        "DELETE FROM thread_custom_names WHERE thread_id = ?1",
                        (thread_id.as_str(),),
                    )
                    .await
                    .context("thread_custom_names の削除に失敗")?;
                }
                Ok(())
            })
        })
    }

    /// 人の手で名前を付けたスレッドの id 一覧（起動時の復元で一括で読む）。
    pub fn load_custom_named_threads(&self) -> Result<Vec<String>> {
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query("SELECT thread_id FROM thread_custom_names", ())
                    .await
                    .context("thread_custom_names の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows
                    .next()
                    .await
                    .context("thread_custom_names 行の取得に失敗")?
                {
                    result.push(row.get_value(0)?.as_text().context("thread_id")?.clone());
                }
                Ok(result)
            })
        })
    }

    /// スレッドのミュート（トースト・通知音・OS 通知を出さない）を記録する。ミュートしている
    /// スレッドだけが行を持つ（解除で行ごと消す）＝既定の「鳴る」は行が無い状態。
    pub fn set_thread_muted(&self, thread_id: &str, muted: bool) -> Result<()> {
        let thread_id = thread_id.to_string();
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                if muted {
                    conn.execute(
                        "INSERT INTO thread_mutes (thread_id, updated_at) VALUES (?1, ?2)
                         ON CONFLICT(thread_id) DO UPDATE SET updated_at = ?2",
                        (thread_id.as_str(), now),
                    )
                    .await
                    .context("thread_mutes の記録に失敗")?;
                } else {
                    conn.execute(
                        "DELETE FROM thread_mutes WHERE thread_id = ?1",
                        (thread_id.as_str(),),
                    )
                    .await
                    .context("thread_mutes の解除に失敗")?;
                }
                Ok(())
            })
        })
    }

    /// ミュート中のスレッド id の一覧（起動時の復元で一括で読む）。
    pub fn load_muted_threads(&self) -> Result<Vec<String>> {
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query("SELECT thread_id FROM thread_mutes", ())
                    .await
                    .context("thread_mutes の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows.next().await.context("thread_mutes 行の取得に失敗")?
                {
                    result.push(row.get_value(0)?.as_text().context("thread_id")?.clone());
                }
                Ok(result)
            })
        })
    }

    /// 未確認（ターンが終わった後、まだ見ていない）の印を書く。`None` で消す。
    /// `Some(true)` は中断・失敗で終わった印（見た目を分ける）。再起動を越えて残すため。
    pub fn set_thread_unseen(&self, thread_id: &str, interrupted: Option<bool>) -> Result<()> {
        let thread_id = thread_id.to_string();
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                match interrupted {
                    Some(interrupted) => {
                        conn.execute(
                            "INSERT INTO thread_unseen (thread_id, interrupted, updated_at)
                             VALUES (?1, ?2, ?3)
                             ON CONFLICT(thread_id)
                             DO UPDATE SET interrupted = ?2, updated_at = ?3",
                            (thread_id.as_str(), i64::from(interrupted), now),
                        )
                        .await
                        .context("thread_unseen の記録に失敗")?;
                    }
                    None => {
                        conn.execute(
                            "DELETE FROM thread_unseen WHERE thread_id = ?1",
                            (thread_id.as_str(),),
                        )
                        .await
                        .context("thread_unseen の解除に失敗")?;
                    }
                }
                Ok(())
            })
        })
    }

    /// 未確認のスレッド id と、中断・失敗で終わったか（起動時の復元で一括で読む）。
    pub fn load_unseen_threads(&self) -> Result<Vec<(String, bool)>> {
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query("SELECT thread_id, interrupted FROM thread_unseen", ())
                    .await
                    .context("thread_unseen の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows.next().await.context("thread_unseen 行の取得に失敗")?
                {
                    let thread_id = row.get_value(0)?.as_text().context("thread_id")?.clone();
                    let interrupted = *row.get_value(1)?.as_integer().context("interrupted")? != 0;
                    result.push((thread_id, interrupted));
                }
                Ok(result)
            })
        })
    }

    /// Chat モードのスレッドの付帯情報を 1 件ぶん書く（`docs/CHAT.md` §2.3 / §3.2）。
    ///
    /// フォルダの場所は**作成後に変えない**（エージェントはセッションを cwd のパス文字列で引く）ので、
    /// 再開のたびにここから同じパスを引く。添付と書き込み許可は「ファイルを渡す = 触ってよいと
    /// 伝える」の記憶で、再起動をまたいで同じ裁定をするために残す。3 つは一緒に動くので 1 回で置換する。
    pub fn set_thread_chat(
        &self,
        thread_id: &str,
        dir: Option<&str>,
        attachments: &[String],
        write_grants: &[String],
    ) -> Result<()> {
        let thread_id = thread_id.to_string();
        let dir = dir.map(str::to_string);
        let paths: Vec<(String, &'static str)> = attachments
            .iter()
            .map(|path| (path.clone(), "attachment"))
            .chain(write_grants.iter().map(|path| (path.clone(), "grant")))
            .collect();
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "INSERT INTO thread_chats (thread_id, dir, pinned, updated_at)
                     VALUES (?1, ?2, 0, ?3)
                     ON CONFLICT(thread_id) DO UPDATE SET dir = ?2, updated_at = ?3",
                    (thread_id.as_str(), dir.as_deref(), now),
                )
                .await
                .context("thread_chats の upsert に失敗")?;
                conn.execute(
                    "DELETE FROM thread_chat_paths WHERE thread_id = ?1",
                    (thread_id.as_str(),),
                )
                .await
                .context("thread_chat_paths の置換に失敗")?;
                for (path, role) in &paths {
                    conn.execute(
                        "INSERT OR IGNORE INTO thread_chat_paths (thread_id, role, path)
                         VALUES (?1, ?2, ?3)",
                        (thread_id.as_str(), *role, path.as_str()),
                    )
                    .await
                    .context("thread_chat_paths の追加に失敗")?;
                }
                Ok(())
            })
        })
    }

    /// チャットのピン留めを切り替える（一覧の先頭に固定）。まだ 1 通も送っていないチャット
    /// （＝フォルダが無い）でも留められるよう、行が無ければ作る。
    pub fn set_thread_chat_pinned(&self, thread_id: &str, pinned: bool) -> Result<()> {
        let thread_id = thread_id.to_string();
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "INSERT INTO thread_chats (thread_id, dir, pinned, updated_at)
                     VALUES (?1, NULL, ?2, ?3)
                     ON CONFLICT(thread_id) DO UPDATE SET pinned = ?2, updated_at = ?3",
                    (thread_id.as_str(), i64::from(pinned), now),
                )
                .await
                .context("thread_chats のピン留めに失敗")?;
                Ok(())
            })
        })
    }

    /// 全チャットの付帯情報。起動時と一覧の描画で一括で読む（件数はチャットの数＝小さい）。
    pub fn load_thread_chats(&self) -> Result<Vec<ThreadChatRecord>> {
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut records: Vec<ThreadChatRecord> = Vec::new();
                let mut rows = conn
                    .query(
                        "SELECT thread_id, dir, pinned FROM thread_chats ORDER BY thread_id",
                        (),
                    )
                    .await
                    .context("thread_chats の読み出しに失敗")?;
                while let Some(row) = rows.next().await.context("thread_chats 行の取得に失敗")?
                {
                    records.push(ThreadChatRecord {
                        thread_id: row.get_value(0)?.as_text().context("thread_id")?.clone(),
                        dir: row.get_value(1)?.as_text().cloned(),
                        pinned: *row.get_value(2)?.as_integer().context("pinned")? != 0,
                        attachments: Vec::new(),
                        write_grants: Vec::new(),
                    });
                }
                let mut rows = conn
                    .query(
                        "SELECT thread_id, role, path FROM thread_chat_paths ORDER BY rowid",
                        (),
                    )
                    .await
                    .context("thread_chat_paths の読み出しに失敗")?;
                while let Some(row) = rows
                    .next()
                    .await
                    .context("thread_chat_paths 行の取得に失敗")?
                {
                    let thread_id = row.get_value(0)?.as_text().context("thread_id")?.clone();
                    let role = row.get_value(1)?.as_text().context("role")?.clone();
                    let path = row.get_value(2)?.as_text().context("path")?.clone();
                    let Some(record) = records
                        .iter_mut()
                        .find(|record| record.thread_id == thread_id)
                    else {
                        continue;
                    };
                    match role.as_str() {
                        "attachment" => record.attachments.push(path),
                        "grant" => record.write_grants.push(path),
                        _ => {}
                    }
                }
                Ok(records)
            })
        })
    }

    /// 本文に `query` を含むスレッド（`project` 列が `scope` のものだけ・閉じたものを除く・新しい順）。
    /// 戻り値: (thread_id, 一致した turn の本文)。1 スレッド 1 件（最新の一致）。
    ///
    /// Chat の全文検索（`docs/CHAT.md` §4.1）。中身は [`Self::search_thread_turns`] をスコープで絞った物。
    pub fn search_turns(
        &self,
        scope: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<(String, String)>> {
        Ok(self
            .search_thread_turns(Some(scope), false, query, limit)?
            .into_iter()
            .map(|hit| (hit.thread_id, hit.excerpt))
            .collect())
    }

    /// 全スレッドの全文検索（O15）。本文（人の発話とエージェントの本文）に `query` を含むスレッドを、
    /// 一致した発話の新しい順に返す。1 スレッド 1 件（そのスレッドで最新の一致）。
    ///
    /// `scope` = `threads.project` で絞る（`None` = Editor / Fleet / Chat の全部）。
    /// `include_archived` = 閉じたスレッドも含める（履歴ビューは含める・Chat の一覧は含めない）。
    ///
    /// 件数と本文量なら `LIKE` で足りる（FTS の表を足すと書き込みのたびに索引を更新する費用が常時
    /// かかる）。一致した turn をスレッドごとに 1 回の走査で集めてから、スレッドのメタを引く。
    ///
    /// **上限**: 件数は `limit`（最大 [`SEARCH_MAX_HITS`]）、1 件の大きさは抜粋の
    /// [`SEARCH_EXCERPT_CHARS`] 文字（本文は SQL の中で切り、丸ごと読み出さない）、検索語は
    /// [`SEARCH_QUERY_MAX_CHARS`] 文字まで。空の語は何も返さない（全件にならない）。
    pub fn search_thread_turns(
        &self,
        scope: Option<&str>,
        include_archived: bool,
        query: &str,
        limit: usize,
    ) -> Result<Vec<TurnSearchHit>> {
        let query: String = query.trim().chars().take(SEARCH_QUERY_MAX_CHARS).collect();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let scope = scope.map(str::to_string);
        // `LIKE` のワイルドカードを字面として扱う（`100%` で検索して全件が返るのを防ぐ）。
        let pattern = format!(
            "%{}%",
            query
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        let limit = limit.min(SEARCH_MAX_HITS) as i64;
        self.run(move |conn| {
            futures::executor::block_on(async {
                // 抜粋の位置: `LIKE` と同じく ASCII だけ大文字小文字を無視して最初の一致を探す
                // （SQLite の lower() も ASCII だけを畳む）。`substr` / `instr` / `length` は文字単位。
                let mut rows = conn
                    .query(
                        "SELECT hits.thread_id, threads.name, threads.project, threads.color_index,
                                threads.archived, turns.id, turns.role,
                                substr(turns.content, hits.excerpt_start, ?6),
                                hits.excerpt_start, length(turns.content), turns.created_at,
                                threads.created_at,
                                (SELECT MAX(inputs.created_at) FROM turns AS inputs
                                  WHERE inputs.thread_id = threads.id AND inputs.role = 'user')
                         FROM (SELECT grouped.thread_id, grouped.turn_id,
                                      max(1, instr(lower(matched.content), lower(?5)) - ?7)
                                          AS excerpt_start
                               FROM (SELECT thread_id, MAX(id) AS turn_id FROM turns
                                     WHERE role IN ('user', 'agent')
                                       AND content LIKE ?1 ESCAPE '\\'
                                     GROUP BY thread_id) AS grouped
                               JOIN turns AS matched ON matched.id = grouped.turn_id) AS hits
                         JOIN turns ON turns.id = hits.turn_id
                         JOIN threads ON threads.id = hits.thread_id
                         WHERE (?2 IS NULL OR threads.project = ?2)
                           AND (?3 = 1 OR threads.archived = 0)
                         ORDER BY hits.turn_id DESC LIMIT ?4",
                        (
                            pattern.as_str(),
                            scope.as_deref(),
                            i64::from(include_archived),
                            limit,
                            query.as_str(),
                            SEARCH_EXCERPT_CHARS,
                            SEARCH_EXCERPT_BEFORE,
                        ),
                    )
                    .await
                    .context("turns の検索に失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows.next().await.context("検索結果の取得に失敗")? {
                    let excerpt = row.get_value(7)?.as_text().context("excerpt")?.clone();
                    let start = *row.get_value(8)?.as_integer().context("excerpt start")?;
                    let total = *row.get_value(9)?.as_integer().context("content length")?;
                    let shown = excerpt.chars().count() as i64;
                    let mut marked = String::with_capacity(excerpt.len() + 6);
                    if start > 1 {
                        marked.push('…');
                    }
                    marked.push_str(&excerpt);
                    if start - 1 + shown < total {
                        marked.push('…');
                    }
                    result.push(TurnSearchHit {
                        thread_id: row.get_value(0)?.as_text().context("thread_id")?.clone(),
                        thread_name: row.get_value(1)?.as_text().context("name")?.clone(),
                        project: row.get_value(2)?.as_text().context("project")?.clone(),
                        color_index: *row.get_value(3)?.as_integer().context("color")?,
                        archived: *row.get_value(4)?.as_integer().context("archived")? != 0,
                        turn_id: *row.get_value(5)?.as_integer().context("turn id")?,
                        role: row.get_value(6)?.as_text().context("role")?.clone(),
                        excerpt: marked,
                        created_at: *row.get_value(10)?.as_integer().context("created_at")?,
                        thread_created_at: *row
                            .get_value(11)?
                            .as_integer()
                            .context("thread created_at")?,
                        thread_last_input_at: row.get_value(12)?.as_integer().copied(),
                    });
                }
                Ok(result)
            })
        })
    }

    /// スレッドの turn のうち、行 id が `turn_id` 以上のものの数（O15）。全文検索で一致した発話を開く
    /// とき、復元する turn の数をそれが入るところまで広げるのに使う（既定の直近 200 件の外にありうる）。
    pub fn count_turns_since(&self, thread_id: &str, turn_id: i64) -> Result<i64> {
        let thread_id = thread_id.to_string();
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT COUNT(*) FROM turns WHERE thread_id = ?1 AND id >= ?2",
                        (thread_id.as_str(), turn_id),
                    )
                    .await
                    .context("turns の数え上げに失敗")?;
                let row = rows
                    .next()
                    .await
                    .context("turns の数の取得に失敗")?
                    .context("COUNT の行が無い")?;
                Ok(*row.get_value(0)?.as_integer().context("count")?)
            })
        })
    }

    /// スレッドを会話ごと削除する（threads 1 行 + その turns 全行 + ACP セッション id）。
    /// 過去バージョンが新プロジェクトへ種付けしたデモスレッドの掃除（agent_panel・2026-08-17）に使う。
    pub fn delete_thread(&self, id: &str) -> Result<()> {
        let id = id.to_string();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "DELETE FROM thread_sessions WHERE thread_id = ?1",
                    (id.as_str(),),
                )
                .await
                .context("thread_sessions の削除に失敗")?;
                conn.execute(
                    "DELETE FROM thread_past_sessions WHERE thread_id = ?1",
                    (id.as_str(),),
                )
                .await
                .context("thread_past_sessions の削除に失敗")?;
                conn.execute(
                    "DELETE FROM thread_custom_names WHERE thread_id = ?1",
                    (id.as_str(),),
                )
                .await
                .context("thread_custom_names の削除に失敗")?;
                conn.execute(
                    "DELETE FROM thread_mutes WHERE thread_id = ?1",
                    (id.as_str(),),
                )
                .await
                .context("thread_mutes の削除に失敗")?;
                conn.execute(
                    "DELETE FROM thread_unseen WHERE thread_id = ?1",
                    (id.as_str(),),
                )
                .await
                .context("thread_unseen の削除に失敗")?;
                conn.execute(
                    "DELETE FROM thread_chat_paths WHERE thread_id = ?1",
                    (id.as_str(),),
                )
                .await
                .context("thread_chat_paths の削除に失敗")?;
                conn.execute(
                    "DELETE FROM thread_chats WHERE thread_id = ?1",
                    (id.as_str(),),
                )
                .await
                .context("thread_chats の削除に失敗")?;
                conn.execute("DELETE FROM turns WHERE thread_id = ?1", (id.as_str(),))
                    .await
                    .context("turns の削除に失敗")?;
                conn.execute("DELETE FROM threads WHERE id = ?1", (id.as_str(),))
                    .await
                    .context("threads の削除に失敗")?;
                Ok(())
            })
        })
    }

    /// 全スレッドのメタ（updated_at 降順）。
    /// 戻り値: (id, name, color_index, project, branch, agent, model, tokens_used, tokens_limit,
    ///          created_at, last_input_at)。
    /// last_input_at = 最後の user turn の時刻（unix ms・入力が無ければ None）。スキーマは
    /// 変えず turns から導出する（「いつスタートして最終いつ入力したか」の表示用・M14）。
    #[allow(clippy::type_complexity)]
    pub fn load_threads(
        &self,
    ) -> Result<
        Vec<(
            String,
            String,
            i64,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            i64,
            i64,
            i64,
            Option<i64>,
        )>,
    > {
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT id, name, color_index, project, branch, agent, model, tokens_used, tokens_limit,
                                created_at,
                                (SELECT MAX(created_at) FROM turns
                                  WHERE turns.thread_id = threads.id AND turns.role = 'user')
                         FROM threads WHERE archived = 0 ORDER BY updated_at DESC",
                        (),
                    )
                    .await
                    .context("threads の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows.next().await.context("threads 行の取得に失敗")? {
                    result.push((
                        row.get_value(0)?.as_text().context("id")?.clone(),
                        row.get_value(1)?.as_text().context("name")?.clone(),
                        *row.get_value(2)?.as_integer().context("color")?,
                        row.get_value(3)?.as_text().context("project")?.clone(),
                        row.get_value(4)?.as_text().cloned(),
                        row.get_value(5)?.as_text().cloned(),
                        row.get_value(6)?.as_text().cloned(),
                        *row.get_value(7)?.as_integer().context("used")?,
                        *row.get_value(8)?.as_integer().context("limit")?,
                        *row.get_value(9)?.as_integer().context("created")?,
                        row.get_value(10)?.as_integer().copied(),
                    ));
                }
                Ok(result)
            })
        })
    }

    /// 履歴ビュー用: 全スレッドのメタ（**アーカイブ済みも含む**・updated_at 降順・#5）。
    /// 戻り値: (id, name, color_index, project, branch, tokens_used, archived,
    ///          created_at, last_input_at)。last_input_at は [`Self::load_threads`] と同じ導出。
    #[allow(clippy::type_complexity)]
    pub fn load_all_threads(
        &self,
    ) -> Result<
        Vec<(
            String,
            String,
            i64,
            String,
            Option<String>,
            i64,
            bool,
            i64,
            Option<i64>,
        )>,
    > {
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT id, name, color_index, project, branch, tokens_used, archived,
                                created_at,
                                (SELECT MAX(created_at) FROM turns
                                  WHERE turns.thread_id = threads.id AND turns.role = 'user')
                         FROM threads ORDER BY updated_at DESC",
                        (),
                    )
                    .await
                    .context("全 threads の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows.next().await.context("threads 行の取得に失敗")? {
                    result.push((
                        row.get_value(0)?.as_text().context("id")?.clone(),
                        row.get_value(1)?.as_text().context("name")?.clone(),
                        *row.get_value(2)?.as_integer().context("color")?,
                        row.get_value(3)?.as_text().context("project")?.clone(),
                        row.get_value(4)?.as_text().cloned(),
                        *row.get_value(5)?.as_integer().context("used")?,
                        *row.get_value(6)?.as_integer().context("archived")? != 0,
                        *row.get_value(7)?.as_integer().context("created")?,
                        row.get_value(8)?.as_integer().copied(),
                    ));
                }
                Ok(result)
            })
        })
    }

    /// 1 スレッドの直近 `limit` turn（古い順で返す = transcript にそのまま積める）。
    pub fn load_recent_turns(&self, thread_id: &str, limit: i64) -> Result<Vec<(String, String)>> {
        let thread_id = thread_id.to_string();
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT role, content FROM (
                            SELECT id, role, content FROM turns WHERE thread_id = ?1
                            ORDER BY id DESC LIMIT ?2
                         ) ORDER BY id ASC",
                        (thread_id.as_str(), limit),
                    )
                    .await
                    .context("turns の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows.next().await.context("turns 行の取得に失敗")? {
                    result.push((
                        row.get_value(0)?.as_text().context("role")?.clone(),
                        row.get_value(1)?.as_text().context("content")?.clone(),
                    ));
                }
                Ok(result)
            })
        })
    }

    /// スレッドをアーカイブ（一覧から消す・行は残す = 台帳集計は生きる）。
    pub fn archive_thread(&self, thread_id: &str) -> Result<()> {
        let thread_id = thread_id.to_string();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "UPDATE threads SET archived = 1 WHERE id = ?1",
                    (thread_id.as_str(),),
                )
                .await
                .context("threads のアーカイブに失敗")?;
                Ok(())
            })
        })
    }

    /// アーカイブを解除する（⌘⇧T / 履歴から開き直したスレッドを一覧へ戻す）。
    /// 解除しないと、開き直したタブが次回起動で消える（閉じ判定の逆側の取りこぼし）。
    pub fn unarchive_thread(&self, thread_id: &str) -> Result<()> {
        let thread_id = thread_id.to_string();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "UPDATE threads SET archived = 0 WHERE id = ?1",
                    (thread_id.as_str(),),
                )
                .await
                .context("threads のアーカイブ解除に失敗")?;
                Ok(())
            })
        })
    }

    // ── checkpoint（M12-2・content-addressed。DECISIONS 決定ログ 2026-07-17） ──

    /// checkpoint を 1 つ記録する。`files` は (パス, その時点の内容。None = 当時ファイルが無かった)。
    /// 内容は SHA-256 で blob ディレクトリへ（同一内容は 1 個 = 重複排除）。checkpoint id を返す。
    pub fn save_checkpoint(
        &self,
        thread_id: &str,
        label: &str,
        files: Vec<(PathBuf, Option<String>)>,
        blobs_dir: &Path,
    ) -> Result<i64> {
        let (thread_id, label) = (thread_id.to_string(), label.to_string());
        let blobs_dir = blobs_dir.to_path_buf();
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "INSERT INTO checkpoints (thread_id, label, created_at) VALUES (?1, ?2, ?3)",
                    (thread_id.as_str(), label.as_str(), now),
                )
                .await
                .context("checkpoints の追記に失敗")?;
                let mut rows = conn
                    .query("SELECT last_insert_rowid()", ())
                    .await
                    .context("checkpoint id の取得に失敗")?;
                let id = match rows.next().await.context("id 行の取得に失敗")? {
                    Some(row) => *row.get_value(0)?.as_integer().context("id が整数でない")?,
                    None => anyhow::bail!("checkpoint id が返らない"),
                };
                for (path, content) in files {
                    let hash = match content {
                        Some(content) => Some(write_blob(&blobs_dir, &content)?),
                        None => None,
                    };
                    conn.execute(
                        "INSERT OR REPLACE INTO checkpoint_files (checkpoint_id, path, hash) VALUES (?1, ?2, ?3)",
                        (id, path.to_string_lossy().as_ref(), hash.as_deref()),
                    )
                    .await
                    .context("checkpoint_files の追記に失敗")?;
                }
                Ok(id)
            })
        })
    }

    /// checkpoint の中身（パス, 当時の内容。None = 当時無かった → 復元では削除）。
    pub fn load_checkpoint(
        &self,
        checkpoint_id: i64,
        blobs_dir: &Path,
    ) -> Result<Vec<(PathBuf, Option<String>)>> {
        let blobs_dir = blobs_dir.to_path_buf();
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT path, hash FROM checkpoint_files WHERE checkpoint_id = ?1",
                        (checkpoint_id,),
                    )
                    .await
                    .context("checkpoint_files の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows.next().await.context("checkpoint 行の取得に失敗")?
                {
                    let path = PathBuf::from(row.get_value(0)?.as_text().context("path")?.clone());
                    let content = match row.get_value(1)? {
                        turso::Value::Text(hash) => Some(read_blob(&blobs_dir, &hash)?),
                        _ => None,
                    };
                    result.push((path, content));
                }
                Ok(result)
            })
        })
    }

    /// スレッドの checkpoint 一覧（新しい順）: (id, label, created_at)。
    pub fn list_checkpoints(&self, thread_id: &str) -> Result<Vec<(i64, String, i64)>> {
        let thread_id = thread_id.to_string();
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT id, label, created_at FROM checkpoints WHERE thread_id = ?1 ORDER BY id DESC",
                        (thread_id.as_str(),),
                    )
                    .await
                    .context("checkpoints の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows.next().await.context("checkpoints 行の取得に失敗")? {
                    result.push((
                        *row.get_value(0)?.as_integer().context("id")?,
                        row.get_value(1)?.as_text().context("label")?.clone(),
                        *row.get_value(2)?.as_integer().context("at")?,
                    ));
                }
                Ok(result)
            })
        })
    }

    // ── ターンごとの使用量（O11）。Stats の日別集計と、コスト差分の基準の引き継ぎに使う ──

    /// ターン 1 回分の使用量を 1 行追記する（ターンが終わった時）。トークンの報告が無ければ NULL。
    pub fn record_turn_usage(&self, record: &TurnUsageRecord) -> Result<()> {
        let record = record.clone();
        let count = |value: u64| i64::try_from(value).unwrap_or(i64::MAX);
        let tokens = record.tokens;
        let field =
            |pick: fn(&TurnTokenCounts) -> u64| tokens.as_ref().map(|tokens| count(pick(tokens)));
        let (input, output, cached_read, cached_write, total) = (
            field(|tokens| tokens.input),
            field(|tokens| tokens.output),
            field(|tokens| tokens.cached_read),
            field(|tokens| tokens.cached_write),
            field(|tokens| tokens.total),
        );
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "INSERT INTO turn_usage (thread_id, agent, ended_at, input_tokens, output_tokens,
                        cached_read_tokens, cached_write_tokens, total_tokens, cost_usd, session_cost_usd)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    (
                        record.thread_id.as_str(),
                        record.agent.as_str(),
                        record.ended_at,
                        input,
                        output,
                        cached_read,
                        cached_write,
                        total,
                        record.cost_usd,
                        record.session_cost_usd,
                    ),
                )
                .await
                .context("turn_usage の追記に失敗")?;
                Ok(())
            })
        })
    }

    /// そのスレッドで最後に記録した「会話の累計コスト」（USD）。再起動後に `session/load` で引き継いだ
    /// 会話は、最初の累計に過去の分を含むので、その差分の基準にする。記録が無ければ `None`。
    pub fn last_session_cost(&self, thread_id: &str) -> Result<Option<f64>> {
        let thread_id = thread_id.to_string();
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT session_cost_usd FROM turn_usage
                         WHERE thread_id = ?1 AND session_cost_usd IS NOT NULL
                         ORDER BY id DESC LIMIT 1",
                        (thread_id.as_str(),),
                    )
                    .await
                    .context("turn_usage の読み出しに失敗")?;
                match rows.next().await.context("turn_usage 行の取得に失敗")? {
                    Some(row) => Ok(row.get_value(0)?.as_real().copied()),
                    None => Ok(None),
                }
            })
        })
    }

    /// `since_ms` 以降のターンを、ローカル日付 × エージェントで集計する（新しい日から・同じ日は
    /// エージェント名順）。`offset_ms` はローカル時刻と UTC の差（日付の境目をローカルの 0 時にする）。
    /// 報告の無いターン（NULL）は合計に入れず（0 として足さない）、報告のあったターンの数を添える。
    pub fn daily_usage(&self, since_ms: i64, offset_ms: i64) -> Result<Vec<DailyUsage>> {
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT (ended_at + ?2) / 86400000 AS day, agent, COUNT(*), SUM(total_tokens),
                                COUNT(total_tokens), SUM(cost_usd), COUNT(cost_usd)
                         FROM turn_usage WHERE ended_at >= ?1
                         GROUP BY (ended_at + ?2) / 86400000, agent
                         ORDER BY day DESC, agent",
                        (since_ms, offset_ms),
                    )
                    .await
                    .context("日別の使用量の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows.next().await.context("日別の使用量の取得に失敗")?
                {
                    result.push(DailyUsage {
                        day: *row.get_value(0)?.as_integer().context("day")?,
                        agent: row.get_value(1)?.as_text().context("agent")?.clone(),
                        turns: *row.get_value(2)?.as_integer().context("turns")?,
                        // 報告が 1 つも無ければ SUM は NULL＝`None`（0 にしない）。
                        total_tokens: row.get_value(3)?.as_integer().copied(),
                        token_turns: *row.get_value(4)?.as_integer().context("token_turns")?,
                        cost_usd: {
                            let cost = row.get_value(5)?;
                            cost.as_real()
                                .copied()
                                .or_else(|| cost.as_integer().map(|value| *value as f64))
                        },
                        cost_turns: *row.get_value(6)?.as_integer().context("cost_turns")?,
                    });
                }
                Ok(result)
            })
        })
    }

    // ── プロジェクト色（scope + path → 0xRRGGBB）。手動選択も初回の自動割当もここへ焼く ──
    //
    // 識別色をレールの並び順に依存させないための台帳（2026-09-07）。scope は local か
    // リモートのホスト鍵（`record_remote_project` と同じ文字列）。`.necoder/settings.json` が
    // あればそちらが優先で、この表はその写し + 自動割当の記憶。

    /// 全プロジェクト色を読む（(scope, path, color)）。起動時に 1 往復で済ませるための一括読み。
    pub fn load_project_colors(&self) -> Result<Vec<(String, String, u32)>> {
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query("SELECT scope, path, color FROM project_colors", ())
                    .await
                    .context("project_colors の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows.next().await.context("project_colors 行の取得に失敗")?
                {
                    let scope = row.get_value(0)?.as_text().context("scope")?.clone();
                    let path = row.get_value(1)?.as_text().context("path")?.clone();
                    let color = *row
                        .get_value(2)?
                        .as_integer()
                        .context("color が整数でない")?;
                    result.push((scope, path, color as u32));
                }
                Ok(result)
            })
        })
    }

    /// 1 プロジェクトの色（0xRRGGBB）を読む。無ければ None。
    pub fn project_color(&self, scope: &str, path: &str) -> Result<Option<u32>> {
        let scope = scope.to_string();
        let path = path.to_string();
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT color FROM project_colors WHERE scope = ?1 AND path = ?2",
                        (scope.as_str(), path.as_str()),
                    )
                    .await
                    .context("project_colors の読み出しに失敗")?;
                match rows.next().await.context("project_colors 行の取得に失敗")? {
                    Some(row) => {
                        let color = *row
                            .get_value(0)?
                            .as_integer()
                            .context("color が整数でない")?;
                        Ok(Some(color as u32))
                    }
                    None => Ok(None),
                }
            })
        })
    }

    /// 1 プロジェクトに色（0xRRGGBB）を割り当てて保存する（upsert）。
    pub fn set_project_color(&self, scope: &str, path: &str, color: u32) -> Result<()> {
        let scope = scope.to_string();
        let path = path.to_string();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "INSERT INTO project_colors (scope, path, color) VALUES (?1, ?2, ?3)
                     ON CONFLICT(scope, path) DO UPDATE SET color = ?3",
                    (scope.as_str(), path.as_str(), color as i64),
                )
                .await
                .context("project_colors の書き込みに失敗")?;
                Ok(())
            })
        })
    }

    /// リモートホストで最後に開いたプロジェクトパスを読む（SSH ピッカーの即接続用・M13 #2d）。
    pub fn host_last_path(&self, host: &str) -> Result<Option<String>> {
        let host = host.to_string();
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT path FROM host_last_path WHERE host = ?1",
                        (host.as_str(),),
                    )
                    .await
                    .context("host_last_path の読み出しに失敗")?;
                match rows.next().await.context("host_last_path 行の取得に失敗")? {
                    Some(row) => Ok(Some(
                        row.get_value(0)?
                            .as_text()
                            .context("path が文字列でない")?
                            .clone(),
                    )),
                    None => Ok(None),
                }
            })
        })
    }

    /// リモートホストで開いたプロジェクトパスを記録する（upsert・M13 #2d）。
    pub fn set_host_last_path(&self, host: &str, path: &str) -> Result<()> {
        let host = host.to_string();
        let path = path.to_string();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "INSERT INTO host_last_path (host, path) VALUES (?1, ?2)
                     ON CONFLICT(host) DO UPDATE SET path = ?2",
                    (host.as_str(), path.as_str()),
                )
                .await
                .context("host_last_path の書き込みに失敗")?;
                Ok(())
            })
        })
    }

    /// リモートで開いたプロジェクトを記録する（host+path で upsert・opened_at 更新・SSH 履歴）。
    /// ルート = remote $HOME の「ブラウズ接続」は呼び出し側で除外する（プロジェクトだけ残す）。
    pub fn record_remote_project(&self, host: &str, path: &str, name: &str) -> Result<()> {
        let host = host.to_string();
        let path = path.to_string();
        let name = name.to_string();
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "INSERT INTO remote_projects (host, path, name, opened_at) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(host, path) DO UPDATE SET name = ?3, opened_at = ?4",
                    (host.as_str(), path.as_str(), name.as_str(), now),
                )
                .await
                .context("remote_projects の書き込みに失敗")?;
                Ok(())
            })
        })
    }

    /// 最近開いたリモートプロジェクト（opened_at 降順）。SSH ピッカーの2階層目に出す。
    /// 戻り値: (host, path, name, opened_at)。UI は host で束ねて表示する。
    #[allow(clippy::type_complexity)]
    pub fn recent_remote_projects(&self) -> Result<Vec<(String, String, String, i64)>> {
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT host, path, name, opened_at FROM remote_projects ORDER BY opened_at DESC",
                        (),
                    )
                    .await
                    .context("remote_projects の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows.next().await.context("remote_projects 行の取得に失敗")? {
                    result.push((
                        row.get_value(0)?.as_text().context("host")?.clone(),
                        row.get_value(1)?.as_text().context("path")?.clone(),
                        row.get_value(2)?.as_text().context("name")?.clone(),
                        *row.get_value(3)?.as_integer().context("opened_at")?,
                    ));
                }
                Ok(result)
            })
        })
    }

    /// ローカルで開いたプロジェクトを記録する（path で upsert・opened_at 更新）。
    /// 「＋」統一オープンの「最近」に remote と混ぜて出す（ローカルの閉じたプロジェクトも辿れる）。
    pub fn record_local_project(&self, path: &str, name: &str) -> Result<()> {
        let path = path.to_string();
        let name = name.to_string();
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "INSERT INTO local_projects (path, name, opened_at) VALUES (?1, ?2, ?3)
                     ON CONFLICT(path) DO UPDATE SET name = ?2, opened_at = ?3",
                    (path.as_str(), name.as_str(), now),
                )
                .await
                .context("local_projects の書き込みに失敗")?;
                Ok(())
            })
        })
    }

    /// 最近開いたローカルプロジェクト（opened_at 降順）。戻り値: (path, name, opened_at)。
    /// 「＋」統一オープンが recent_remote_projects と opened_at でマージして並べる。
    pub fn recent_local_projects(&self) -> Result<Vec<(String, String, i64)>> {
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT path, name, opened_at FROM local_projects ORDER BY opened_at DESC",
                        (),
                    )
                    .await
                    .context("local_projects の読み出しに失敗")?;
                let mut result = Vec::new();
                while let Some(row) = rows.next().await.context("local_projects 行の取得に失敗")?
                {
                    result.push((
                        row.get_value(0)?.as_text().context("path")?.clone(),
                        row.get_value(1)?.as_text().context("name")?.clone(),
                        *row.get_value(2)?.as_integer().context("opened_at")?,
                    ));
                }
                Ok(result)
            })
        })
    }

    /// 「最近のプロジェクト」を削除する（履歴から外す・スコープ "local" or SSH host key）。
    /// scope が "local" ならローカル履歴、それ以外は remote 履歴（host+path）から消す。
    pub fn forget_recent_project(&self, scope: &str, path: &str) -> Result<()> {
        let scope = scope.to_string();
        let path = path.to_string();
        self.run(move |conn| {
            futures::executor::block_on(async {
                if scope == "local" {
                    conn.execute(
                        "DELETE FROM local_projects WHERE path = ?1",
                        (path.as_str(),),
                    )
                    .await
                    .context("local_projects の削除に失敗")?;
                } else {
                    conn.execute(
                        "DELETE FROM remote_projects WHERE host = ?1 AND path = ?2",
                        (scope.as_str(), path.as_str()),
                    )
                    .await
                    .context("remote_projects の削除に失敗")?;
                }
                Ok(())
            })
        })
    }

    // ── 変更レビューの注記（再起動しても残す・束ねる単位ごとに読む） ──

    /// 注記を 1 件書く（同じ id なら上書き）。**`updated_at` が今の行より古い書き込みは捨てる**
    /// （R03: 書き込みが逆順で届いても、新しい本文・状態を古いもので巻き戻さない）。
    pub fn upsert_review_note(&self, note: &ReviewNoteRecord) -> Result<()> {
        let note = note.clone();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "INSERT INTO review_notes
                        (id, scope, target_kind, target, body, state, sent_at, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                     ON CONFLICT(id) DO UPDATE SET
                        scope = ?2, target_kind = ?3, target = ?4, body = ?5, state = ?6,
                        sent_at = ?7, updated_at = ?9
                     WHERE review_notes.updated_at <= ?9",
                    (
                        note.id.as_str(),
                        note.scope.as_str(),
                        note.target_kind.as_str(),
                        note.target.as_str(),
                        note.body.as_str(),
                        note.state.as_str(),
                        note.sent_at,
                        note.created_at,
                        note.updated_at,
                    ),
                )
                .await
                .context("review_notes の書き込みに失敗")?;
                Ok(())
            })
        })
    }

    /// 注記を消す。
    pub fn delete_review_note(&self, id: &str) -> Result<()> {
        let id = id.to_string();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute("DELETE FROM review_notes WHERE id = ?1", (id.as_str(),))
                    .await
                    .context("review_notes の削除に失敗")?;
                Ok(())
            })
        })
    }

    /// 束ねる単位の注記を作った順に読む。
    pub fn load_review_notes(&self, scope: &str) -> Result<Vec<ReviewNoteRecord>> {
        let scope = scope.to_string();
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT id, scope, target_kind, target, body, state, sent_at, created_at,
                                updated_at
                         FROM review_notes WHERE scope = ?1 ORDER BY created_at, id",
                        (scope.as_str(),),
                    )
                    .await
                    .context("review_notes の読み出しに失敗")?;
                let mut notes = Vec::new();
                while let Some(row) = rows.next().await.context("review_notes 行の取得に失敗")?
                {
                    let text = |index: usize| -> Result<String> {
                        Ok(row
                            .get_value(index)?
                            .as_text()
                            .context("review_notes の文字列の列")?
                            .clone())
                    };
                    notes.push(ReviewNoteRecord {
                        id: text(0)?,
                        scope: text(1)?,
                        target_kind: text(2)?,
                        target: text(3)?,
                        body: text(4)?,
                        state: ReviewNoteState::from_str_lossy(&text(5)?),
                        sent_at: row.get_value(6)?.as_integer().copied(),
                        created_at: row.get_value(7)?.as_integer().copied().unwrap_or(0),
                        updated_at: row.get_value(8)?.as_integer().copied().unwrap_or(0),
                    });
                }
                Ok(notes)
            })
        })
    }

    // ── 窓セッション（開プロジェクト列・各プロジェクトの開タブ列。1 窓 = 1 行） ──
    //
    // 旧 `state.json`（全窓共有の 1 ファイル・丸ごと上書き）は「最後に書いた窓が勝つ」ため、
    // 別窓で閉じたタブが次回起動で復活していた（2026-09-03）。窓ごとに行を分け、各窓は自分の行だけを
    // 更新する。payload は workspace 側が決める JSON（storage は中身を解釈しない）。

    /// 窓セッションを upsert する。closed_at は触らない（閉じた後に遅れて届いた書き込みで
    /// 「生存」へ戻さないため。生存へ戻すのは `claim_window_sessions` だけ）。
    pub fn upsert_window_session(&self, window_id: &str, payload: &str) -> Result<()> {
        let window_id = window_id.to_string();
        let payload = payload.to_string();
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                // updated_at は「最後に触った窓」の並び順に使うので、同一ミリ秒でも単調に進める。
                let mut rows = conn
                    .query("SELECT MAX(updated_at) FROM window_sessions", ())
                    .await
                    .context("window_sessions の updated_at 読み出しに失敗")?;
                let latest = match rows.next().await.context("window_sessions 行の取得に失敗")? {
                    Some(row) => row.get_value(0)?.as_integer().copied().unwrap_or(0),
                    None => 0,
                };
                let now = now.max(latest + 1);
                conn.execute(
                    "INSERT INTO window_sessions (window_id, payload, created_at, updated_at, closed_at)
                     VALUES (?1, ?2, ?3, ?3, NULL)
                     ON CONFLICT(window_id) DO UPDATE SET payload = ?2, updated_at = ?3",
                    (window_id.as_str(), payload.as_str(), now),
                )
                .await
                .context("window_sessions の書き込みに失敗")?;
                Ok(())
            })
        })
    }

    /// 窓をユーザーが閉じた印を付ける（起動時の復元対象から外す）。行は消さず、直近に閉じた 1 行だけ残す
    /// ＝全窓を閉じてから終了しても、次回は最後に閉じた窓が戻る（旧 state.json と同じ体感）。
    pub fn mark_window_session_closed(&self, window_id: &str) -> Result<()> {
        let window_id = window_id.to_string();
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                conn.execute(
                    "UPDATE window_sessions SET closed_at = ?2 WHERE window_id = ?1",
                    (window_id.as_str(), now),
                )
                .await
                .context("window_sessions の閉じ印に失敗")?;
                conn.execute(
                    "DELETE FROM window_sessions WHERE closed_at IS NOT NULL AND window_id != ?1",
                    (window_id.as_str(),),
                )
                .await
                .context("古い閉じ済み窓の削除に失敗")?;
                Ok(())
            })
        })
    }

    /// ⌘Q 時: その瞬間に開いていた窓（`live_ids`）以外の生存行へ閉じ印を付ける。
    /// 引数付き起動 → ⌘Q を繰り返すと「生きたまま残る行」が溜まり、次の素起動で全部開いてしまうのを防ぐ
    /// ＝復元対象は常に「最後に終了したときの窓の集合」（VSCode の restoreWindows と同じ意味）。
    /// 閉じ済み行は直近 1 行だけ残す（`mark_window_session_closed` と同じ掃除）。
    pub fn retain_window_sessions(&self, live_ids: &[String]) -> Result<()> {
        let live_ids = live_ids.to_vec();
        let now = unix_ms();
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut rows = conn
                    .query(
                        "SELECT window_id FROM window_sessions WHERE closed_at IS NULL",
                        (),
                    )
                    .await
                    .context("window_sessions の読み出しに失敗")?;
                let mut stale = Vec::new();
                while let Some(row) = rows
                    .next()
                    .await
                    .context("window_sessions 行の取得に失敗")?
                {
                    let id = row.get_value(0)?.as_text().context("window_id")?.clone();
                    if !live_ids.contains(&id) {
                        stale.push(id);
                    }
                }
                for id in stale {
                    conn.execute(
                        "UPDATE window_sessions SET closed_at = ?2 WHERE window_id = ?1",
                        (id.as_str(), now),
                    )
                    .await
                    .context("window_sessions の閉じ印に失敗")?;
                }
                // 閉じ済みは最新 1 行だけ残す（生存行は触らない）。
                conn.execute(
                    "DELETE FROM window_sessions WHERE closed_at IS NOT NULL AND window_id NOT IN (
                        SELECT window_id FROM window_sessions WHERE closed_at IS NOT NULL
                        ORDER BY closed_at DESC, updated_at DESC LIMIT 1)",
                    (),
                )
                .await
                .context("古い閉じ済み窓の削除に失敗")?;
                Ok(())
            })
        })
    }

    /// 起動時に復元する窓セッションを取り出す（(window_id, payload)・updated_at 昇順＝最後に触った窓が末尾）。
    /// 生存中（closed_at IS NULL）の行が 1 つでもあればそれら全部、無ければ最後に閉じた 1 行。
    /// 返した行は「これから開く窓」なので生存へ戻す（closed_at を NULL にする）。
    pub fn claim_window_sessions(&self) -> Result<Vec<(String, String)>> {
        self.run(move |conn| {
            futures::executor::block_on(async {
                let mut result = Vec::new();
                let mut rows = conn
                    .query(
                        "SELECT window_id, payload FROM window_sessions
                         WHERE closed_at IS NULL ORDER BY updated_at ASC",
                        (),
                    )
                    .await
                    .context("window_sessions の読み出しに失敗")?;
                while let Some(row) = rows
                    .next()
                    .await
                    .context("window_sessions 行の取得に失敗")?
                {
                    result.push((
                        row.get_value(0)?.as_text().context("window_id")?.clone(),
                        row.get_value(1)?.as_text().context("payload")?.clone(),
                    ));
                }
                if !result.is_empty() {
                    return Ok(result);
                }
                let mut rows = conn
                    .query(
                        "SELECT window_id, payload FROM window_sessions
                         WHERE closed_at IS NOT NULL ORDER BY closed_at DESC LIMIT 1",
                        (),
                    )
                    .await
                    .context("閉じ済み window_sessions の読み出しに失敗")?;
                if let Some(row) = rows
                    .next()
                    .await
                    .context("window_sessions 行の取得に失敗")?
                {
                    let window_id = row.get_value(0)?.as_text().context("window_id")?.clone();
                    conn.execute(
                        "UPDATE window_sessions SET closed_at = NULL WHERE window_id = ?1",
                        (window_id.as_str(),),
                    )
                    .await
                    .context("window_sessions の復元印に失敗")?;
                    result.push((
                        window_id,
                        row.get_value(1)?.as_text().context("payload")?.clone(),
                    ));
                }
                Ok(result)
            })
        })
    }
}

/// スキーマ初期化（冪等）。将来のマイグレーションは schema_version を見て足す。
async fn initialize_schema(conn: &turso::Connection) -> Result<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS schema_version (version INTEGER NOT NULL)",
        (),
    )
    .await
    .context("schema_version 作成に失敗")?;
    // 窓セッション（1 窓 = 1 行・M13 後追い 2026-09-03）。旧 state.json の後継。
    conn.execute(
        "CREATE TABLE IF NOT EXISTS window_sessions (
            window_id TEXT PRIMARY KEY,
            payload TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            closed_at INTEGER
        )",
        (),
    )
    .await
    .context("window_sessions 作成に失敗")?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS hot_exit (
            scope TEXT NOT NULL DEFAULT 'local',
            path TEXT NOT NULL,
            content TEXT NOT NULL,
            saved_at INTEGER NOT NULL,
            PRIMARY KEY (scope, path)
        )",
        (),
    )
    .await
    .context("hot_exit 作成に失敗")?;
    // 旧スキーマ（path 単独 PK・scope 列なし）からの移行（M13）。hot_exit は transient
    // なので、scope 列が無ければ作り直す（1 度だけ・冪等）。local と remote の同一絶対パスが
    // 衝突して復元先を取り違える事故を防ぐ。
    let has_scope = conn
        .query("SELECT scope FROM hot_exit LIMIT 0", ())
        .await
        .is_ok();
    if !has_scope {
        conn.execute("DROP TABLE IF EXISTS hot_exit", ())
            .await
            .context("旧 hot_exit の削除に失敗")?;
        conn.execute(
            "CREATE TABLE hot_exit (
                scope TEXT NOT NULL DEFAULT 'local',
                path TEXT NOT NULL,
                content TEXT NOT NULL,
                saved_at INTEGER NOT NULL,
                PRIMARY KEY (scope, path)
            )",
            (),
        )
        .await
        .context("hot_exit 作り直しに失敗")?;
    }
    // スレッド永続化（M12-1）。turn 毎 INSERT の追記型。
    conn.execute(
        "CREATE TABLE IF NOT EXISTS threads (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            color_index INTEGER NOT NULL,
            project TEXT NOT NULL,
            branch TEXT,
            agent TEXT,
            model TEXT,
            tokens_used INTEGER NOT NULL DEFAULT 0,
            tokens_limit INTEGER NOT NULL DEFAULT 0,
            archived INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        )",
        (),
    )
    .await
    .context("threads 作成に失敗")?;
    // 旧 DB は agent を保存していなかったため、復元すると全スレッドが Claude Code に戻っていた。
    // nullable のまま足し、旧行だけ UI 側で現在の明示既定へ一方向フォールバックする。
    let has_agent = conn
        .query("SELECT agent FROM threads LIMIT 0", ())
        .await
        .is_ok();
    if !has_agent {
        conn.execute("ALTER TABLE threads ADD COLUMN agent TEXT", ())
            .await
            .context("threads.agent の追加に失敗")?;
    }
    conn.execute(
        "CREATE TABLE IF NOT EXISTS turns (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            thread_id TEXT NOT NULL,
            role TEXT NOT NULL,
            content TEXT NOT NULL,
            created_at INTEGER NOT NULL
        )",
        (),
    )
    .await
    .context("turns 作成に失敗")?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS turns_thread ON turns (thread_id, id)",
        (),
    )
    .await
    .context("turns index 作成に失敗")?;
    // ターンごとの使用量（O11）。エージェントがターンの終わりに報告したトークンと、会話の累計コストの
    // 差分（USD の推定）。`turns` は発話の行（1 ターンに何行も）なので別表にする。`session_cost_usd` は
    // エージェントが報告した累計そのもので、再起動後に引き継いだ会話の差分の基準になる。
    // 報告の無い値は NULL（トークンも。0 と書くと「使っていない」と断定してしまう・R08）。
    conn.execute(
        "CREATE TABLE IF NOT EXISTS turn_usage (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            thread_id TEXT NOT NULL,
            agent TEXT NOT NULL,
            ended_at INTEGER NOT NULL,
            input_tokens INTEGER,
            output_tokens INTEGER,
            cached_read_tokens INTEGER,
            cached_write_tokens INTEGER,
            total_tokens INTEGER,
            cost_usd REAL,
            session_cost_usd REAL
        )",
        (),
    )
    .await
    .context("turn_usage 作成に失敗")?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS turn_usage_ended ON turn_usage (ended_at)",
        (),
    )
    .await
    .context("turn_usage index 作成に失敗")?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS turn_usage_thread ON turn_usage (thread_id, id)",
        (),
    )
    .await
    .context("turn_usage index 作成に失敗")?;
    // スレッドが最後に使った ACP セッション id（`session/load` で会話を引き継ぐ鍵・2026-09-08）。
    // threads 表を広げず別表にする: 列を足すと upsert/load の tuple が全部変わる上、
    // セッション id は「エージェント側の状態への参照」でスレッドのメタとは寿命が違う。
    conn.execute(
        "CREATE TABLE IF NOT EXISTS thread_sessions (
            thread_id TEXT PRIMARY KEY,
            acp_session TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        )",
        (),
    )
    .await
    .context("thread_sessions 作成に失敗")?;
    // スレッドの前の会話 id（O15）。「新しいセッションで続ける」・引き継げずに替わった会話の id を
    // 残す。本文は necoder の transcript に在るので、履歴ビューでエージェントの一覧から除く鍵にする。
    conn.execute(
        "CREATE TABLE IF NOT EXISTS thread_past_sessions (
            acp_session TEXT PRIMARY KEY,
            thread_id TEXT NOT NULL,
            retired_at INTEGER NOT NULL
        )",
        (),
    )
    .await
    .context("thread_past_sessions 作成に失敗")?;
    // 人が手で付けたスレッド名の印（O2・2026-09-26）。エージェントが送ってくる会話名はこの印の
    // あるスレッドを上書きしない。行が在る＝手動。threads 表を広げない理由は thread_sessions と同じ。
    conn.execute(
        "CREATE TABLE IF NOT EXISTS thread_custom_names (
            thread_id TEXT PRIMARY KEY,
            updated_at INTEGER NOT NULL
        )",
        (),
    )
    .await
    .context("thread_custom_names 作成に失敗")?;
    // スレッドのミュート（O12）。ミュート中のスレッドだけが行を持つ。threads 表を広げない理由は
    // thread_sessions と同じ（列を足すと upsert / load の tuple が全部変わる）。
    conn.execute(
        "CREATE TABLE IF NOT EXISTS thread_mutes (
            thread_id TEXT PRIMARY KEY,
            updated_at INTEGER NOT NULL
        )",
        (),
    )
    .await
    .context("thread_mutes 作成に失敗")?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS thread_unseen (
            thread_id TEXT PRIMARY KEY,
            interrupted INTEGER NOT NULL DEFAULT 0,
            updated_at INTEGER NOT NULL
        )",
        (),
    )
    .await
    .context("thread_unseen 作成に失敗")?;
    // Chat モードのスレッドの付帯情報（`docs/CHAT.md`）。threads 表を広げない理由は
    // thread_sessions と同じ。パスは改行を含みうるので 1 行 1 パスの別表にする。
    conn.execute(
        "CREATE TABLE IF NOT EXISTS thread_chats (
            thread_id TEXT PRIMARY KEY,
            dir TEXT,
            pinned INTEGER NOT NULL DEFAULT 0,
            updated_at INTEGER NOT NULL
        )",
        (),
    )
    .await
    .context("thread_chats 作成に失敗")?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS thread_chat_paths (
            thread_id TEXT NOT NULL,
            role TEXT NOT NULL,
            path TEXT NOT NULL,
            PRIMARY KEY (thread_id, role, path)
        )",
        (),
    )
    .await
    .context("thread_chat_paths 作成に失敗")?;
    // checkpoint（M12-2・content-addressed。blob 本体はファイル、ここはメタのみ）。
    conn.execute(
        "CREATE TABLE IF NOT EXISTS checkpoints (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            thread_id TEXT NOT NULL,
            label TEXT NOT NULL,
            created_at INTEGER NOT NULL
        )",
        (),
    )
    .await
    .context("checkpoints 作成に失敗")?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS checkpoint_files (
            checkpoint_id INTEGER NOT NULL,
            path TEXT NOT NULL,
            hash TEXT,
            PRIMARY KEY (checkpoint_id, path)
        )",
        (),
    )
    .await
    .context("checkpoint_files 作成に失敗")?;
    // ホスト別の窓色（M13・リモートの色をローカルに保持）。
    conn.execute(
        "CREATE TABLE IF NOT EXISTS project_colors (
            scope TEXT NOT NULL,
            path TEXT NOT NULL,
            color INTEGER NOT NULL,
            PRIMARY KEY (scope, path)
        )",
        (),
    )
    .await
    .context("project_colors 作成に失敗")?;
    // ホスト別の前回パス（M13 #2d・SSH ピッカーで即接続）。
    conn.execute(
        "CREATE TABLE IF NOT EXISTS host_last_path (
            host TEXT PRIMARY KEY,
            path TEXT NOT NULL
        )",
        (),
    )
    .await
    .context("host_last_path 作成に失敗")?;
    // リモートで開いたプロジェクトの履歴（SSH ピッカーの2階層目・host+path でユニーク）。
    conn.execute(
        "CREATE TABLE IF NOT EXISTS remote_projects (
            host TEXT NOT NULL,
            path TEXT NOT NULL,
            name TEXT NOT NULL,
            opened_at INTEGER NOT NULL,
            PRIMARY KEY (host, path)
        )",
        (),
    )
    .await
    .context("remote_projects 作成に失敗")?;
    // ローカルで開いたプロジェクトの履歴（「＋」統一オープンの「最近」・path でユニーク）。
    conn.execute(
        "CREATE TABLE IF NOT EXISTS local_projects (
            path TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            opened_at INTEGER NOT NULL
        )",
        (),
    )
    .await
    .context("local_projects 作成に失敗")?;
    // Fleet TaskSpace。UI のセル配置とは分離し、再起動・ウィンドウ close 後も task graph の真実を残す。
    conn.execute(
        "CREATE TABLE IF NOT EXISTS task_spaces (
            id TEXT PRIMARY KEY,
            repository_id TEXT NOT NULL,
            root TEXT NOT NULL,
            branch TEXT,
            title TEXT NOT NULL,
            phase TEXT NOT NULL,
            base_oid TEXT,
            head_oid TEXT,
            result_summary TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        )",
        (),
    )
    .await
    .context("task_spaces 作成に失敗")?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS task_spaces_repository
         ON task_spaces (repository_id, updated_at)",
        (),
    )
    .await
    .context("task_spaces repository index 作成に失敗")?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS task_events (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            task_id TEXT NOT NULL,
            kind TEXT NOT NULL,
            payload TEXT NOT NULL,
            created_at INTEGER NOT NULL
        )",
        (),
    )
    .await
    .context("task_events 作成に失敗")?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS task_events_task ON task_events (task_id, id)",
        (),
    )
    .await
    .context("task_events index 作成に失敗")?;
    // Task の依存関係（P6・「B の完了を待って merge」）。列追加でなく別テーブル＝既存 DB 無 migration。
    conn.execute(
        "CREATE TABLE IF NOT EXISTS task_deps (
            task_id TEXT NOT NULL,
            depends_on TEXT NOT NULL,
            PRIMARY KEY (task_id, depends_on)
        )",
        (),
    )
    .await
    .context("task_deps 作成に失敗")?;
    // Task の親子（O21・A07・どの Task から切ったか）。task_deps と同じく別テーブル＝無 migration。
    conn.execute(
        "CREATE TABLE IF NOT EXISTS task_parents (
            task_id TEXT PRIMARY KEY,
            parent_id TEXT NOT NULL
        )",
        (),
    )
    .await
    .context("task_parents 作成に失敗")?;
    // 変更レビューの注記（O7）。対象は JSON 1 列（diff の行・将来はページの要素）で、表を広げずに足せる。
    conn.execute(
        "CREATE TABLE IF NOT EXISTS review_notes (
            id TEXT PRIMARY KEY,
            scope TEXT NOT NULL,
            target_kind TEXT NOT NULL,
            target TEXT NOT NULL,
            body TEXT NOT NULL,
            state TEXT NOT NULL,
            sent_at INTEGER,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        )",
        (),
    )
    .await
    .context("review_notes 作成に失敗")?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS review_notes_scope ON review_notes (scope, created_at)",
        (),
    )
    .await
    .context("review_notes index 作成に失敗")?;
    // Captain がリポジトリの台帳をどこまで読んだか（FLEET-V2 §5.3）。再起動を跨いで未配達の知らせを残す。
    conn.execute(
        "CREATE TABLE IF NOT EXISTS captain_cursors (
            repository_id TEXT PRIMARY KEY,
            last_event_id INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        )",
        (),
    )
    .await
    .context("captain_cursors 作成に失敗")?;
    // Captain の分解案（FLEET-V2 §5.5）。承認されるまで worktree を作らないので、案そのものをここに置く。
    conn.execute(
        "CREATE TABLE IF NOT EXISTS captain_proposals (
            id TEXT PRIMARY KEY,
            repository_id TEXT NOT NULL,
            root TEXT NOT NULL,
            note TEXT,
            tasks TEXT NOT NULL,
            status TEXT NOT NULL,
            outcome TEXT,
            created_at INTEGER NOT NULL,
            resolved_at INTEGER
        )",
        (),
    )
    .await
    .context("captain_proposals 作成に失敗")?;
    // 承認した分解案の行ごとの実行記録（UX-CODE-REVIEW R09）。DB と git を 1 つのトランザクションにできないので、
    // 段の前に書いて、落ちたらその段から（既にある物を使って）やり直す。行は承認と同じトランザクションで置く。
    conn.execute(
        "CREATE TABLE IF NOT EXISTS captain_proposal_rows (
            proposal_id TEXT NOT NULL,
            row_index INTEGER NOT NULL,
            status TEXT NOT NULL,
            step TEXT NOT NULL,
            branch TEXT,
            target TEXT,
            task_id TEXT,
            reason TEXT,
            updated_at INTEGER NOT NULL,
            PRIMARY KEY (proposal_id, row_index)
        )",
        (),
    )
    .await
    .context("captain_proposal_rows 作成に失敗")?;
    Ok(())
}

/// `BEGIN` 済みのトランザクションを結果に応じて確定 / 取り消す。
async fn finish_transaction<T>(conn: &turso::Connection, outcome: Result<T>) -> Result<T> {
    match outcome {
        Ok(value) => {
            conn.execute("COMMIT", ()).await.context("commit")?;
            Ok(value)
        }
        Err(error) => {
            if let Err(rollback) = conn.execute("ROLLBACK", ()).await {
                return Err(error.context(format!("rollback にも失敗: {rollback:#}")));
            }
            Err(error)
        }
    }
}

/// task_spaces への snapshot 置換。単発 upsert と transition（transaction 内）の共通実体。
async fn upsert_task_space_on(
    conn: &turso::Connection,
    task: &TaskSpaceRecord,
    now: i64,
) -> Result<()> {
    conn.execute(
        "INSERT INTO task_spaces
            (id, repository_id, root, branch, title, phase, base_oid, head_oid,
             result_summary, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(id) DO UPDATE SET
            repository_id = ?2, root = ?3, branch = ?4, title = ?5, phase = ?6,
            base_oid = ?7, head_oid = ?8, result_summary = ?9, updated_at = ?11",
        (
            task.id.as_str(),
            task.repository_id.as_str(),
            task.root.to_string_lossy().as_ref(),
            task.branch.as_deref(),
            task.title.as_str(),
            task.phase_column(),
            task.base_oid.as_deref(),
            task.head_oid.as_deref(),
            task.result_summary.as_deref(),
            if task.created_at > 0 {
                task.created_at
            } else {
                now
            },
            now,
        ),
    )
    .await
    .context("task_spaces の upsert に失敗")?;
    if let Some(parent) = &task.parent {
        conn.execute(
            "INSERT INTO task_parents (task_id, parent_id) VALUES (?1, ?2)
             ON CONFLICT(task_id) DO UPDATE SET parent_id = ?2",
            (task.id.as_str(), parent.as_str()),
        )
        .await
        .context("task_parents の書き込みに失敗")?;
    }
    Ok(())
}

/// `captain_proposal_rows` を読む時の列の並び（[`proposal_row_from`] と対）。
const PROPOSAL_ROW_COLUMNS: &str =
    "proposal_id, row_index, status, step, branch, target, task_id, reason, updated_at";

/// [`PROPOSAL_ROW_COLUMNS`] の並びで `offset` 列目から読む。
fn proposal_row_from(row: &turso::Row, offset: usize) -> Result<ProposalRowRecord> {
    let status = row
        .get_value(offset + 2)?
        .as_text()
        .context("row status")?
        .clone();
    let step = row
        .get_value(offset + 3)?
        .as_text()
        .context("row step")?
        .clone();
    Ok(ProposalRowRecord {
        proposal_id: row
            .get_value(offset)?
            .as_text()
            .context("row proposal_id")?
            .clone(),
        row: usize::try_from(
            *row.get_value(offset + 1)?
                .as_integer()
                .context("row_index")?,
        )
        .context("row_index の値")?,
        status: ProposalRowStatus::from_str(&status).context("row status の値")?,
        step: ProposalRowStep::from_str(&step).context("row step の値")?,
        branch: row.get_value(offset + 4)?.as_text().cloned(),
        target: row.get_value(offset + 5)?.as_text().map(PathBuf::from),
        task_id: row.get_value(offset + 6)?.as_text().cloned(),
        reason: row.get_value(offset + 7)?.as_text().cloned(),
        updated_at: *row
            .get_value(offset + 8)?
            .as_integer()
            .context("row updated_at")?,
    })
}

/// 行の記録の書き換え（単発とトランザクションの中の共通実体）。行が無ければエラー。
async fn save_proposal_row_on(
    conn: &turso::Connection,
    record: &ProposalRowRecord,
    now: i64,
) -> Result<()> {
    let row = i64::try_from(record.row).context("行の番号")?;
    let target = record
        .target
        .as_ref()
        .map(|target| target.to_string_lossy().into_owned());
    let changed = conn
        .execute(
            "UPDATE captain_proposal_rows
             SET status = ?3, step = ?4, branch = ?5, target = ?6, task_id = ?7, reason = ?8,
                 updated_at = ?9
             WHERE proposal_id = ?1 AND row_index = ?2",
            (
                record.proposal_id.as_str(),
                row,
                record.status.as_str(),
                record.step.as_str(),
                record.branch.as_deref(),
                target.as_deref(),
                record.task_id.as_deref(),
                record.reason.as_deref(),
                now,
            ),
        )
        .await
        .context("captain_proposal_rows の更新に失敗")?;
    anyhow::ensure!(
        changed > 0,
        "分解案の行の記録が無い: {} の {} 行目",
        record.proposal_id,
        record.row + 1
    );
    Ok(())
}

fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("necoder_storage_{}_{}.db", tag, std::process::id()))
    }

    #[test]
    fn window_sessions_restore_live_windows_or_last_closed() {
        let path = temp_db("window_sessions");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).expect("DB を開ける");

        storage.upsert_window_session("w1", "{\"a\":1}").unwrap();
        storage.upsert_window_session("w2", "{\"b\":2}").unwrap();
        // 上書きは同じ行に入る（行が増えない）+ 最後に触った窓が末尾。
        storage.upsert_window_session("w1", "{\"a\":11}").unwrap();
        let live = storage.claim_window_sessions().unwrap();
        assert_eq!(
            live,
            vec![
                ("w2".to_string(), "{\"b\":2}".to_string()),
                ("w1".to_string(), "{\"a\":11}".to_string()),
            ]
        );

        // w1 を閉じる → 生存中は w2 だけ。閉じた後に遅れて届いた upsert は生存へ戻さない。
        storage.mark_window_session_closed("w1").unwrap();
        storage.upsert_window_session("w1", "{\"a\":12}").unwrap();
        let live = storage.claim_window_sessions().unwrap();
        assert_eq!(live, vec![("w2".to_string(), "{\"b\":2}".to_string())]);

        // w2 も閉じる → 生存中は無し → 最後に閉じた w2 が 1 行だけ返り、復元対象として生存へ戻る
        // （w1 の閉じ済み行は掃除されている）。
        storage.mark_window_session_closed("w2").unwrap();
        let fallback = storage.claim_window_sessions().unwrap();
        assert_eq!(fallback, vec![("w2".to_string(), "{\"b\":2}".to_string())]);
        let live = storage.claim_window_sessions().unwrap();
        assert_eq!(live, vec![("w2".to_string(), "{\"b\":2}".to_string())]);

        // 引数付き起動 → ⌘Q の繰り返しで溜まった行: ⌘Q 時点で開いていた窓だけ生存に残す。
        storage.upsert_window_session("old1", "{}").unwrap();
        storage.upsert_window_session("old2", "{}").unwrap();
        storage.upsert_window_session("w3", "{\"c\":3}").unwrap();
        storage
            .retain_window_sessions(&["w2".to_string(), "w3".to_string()])
            .unwrap();
        let live = storage.claim_window_sessions().unwrap();
        assert_eq!(
            live,
            vec![
                ("w2".to_string(), "{\"b\":2}".to_string()),
                ("w3".to_string(), "{\"c\":3}".to_string()),
            ]
        );

        drop(storage);
        let _ = std::fs::remove_file(&path);
    }

    /// 注記は再起動（DB を開き直す）しても残り、束ねる単位ごとに作った順で読める。
    #[test]
    fn review_notes_persist_per_scope() {
        let path = temp_db("review_notes");
        let _ = std::fs::remove_file(&path);
        let note = |id: &str, scope: &str, created_at: i64| ReviewNoteRecord {
            id: id.to_string(),
            scope: scope.to_string(),
            target_kind: "diff_lines".to_string(),
            target: format!("{{\"path\":\"src/{id}.rs\"}}"),
            body: format!("本文 {id}"),
            state: ReviewNoteState::Unsent,
            sent_at: None,
            created_at,
            updated_at: created_at,
        };
        {
            let storage = Storage::open(&path).expect("DB を開ける");
            storage
                .upsert_review_note(&note("b", "task-1", 20))
                .unwrap();
            storage
                .upsert_review_note(&note("a", "task-1", 10))
                .unwrap();
            storage.upsert_review_note(&note("c", "task-2", 5)).unwrap();
            let mut sent = note("a", "task-1", 10);
            sent.state = ReviewNoteState::Sent;
            sent.sent_at = Some(99);
            sent.body = "直した本文".to_string();
            sent.updated_at = 30;
            storage.upsert_review_note(&sent).unwrap();
            storage.delete_review_note("b").unwrap();
        }
        // 開き直す（= 再起動）。
        let storage = Storage::open(&path).expect("DB を開き直せる");
        let notes = storage.load_review_notes("task-1").unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].id, "a");
        assert_eq!(notes[0].body, "直した本文");
        assert_eq!(notes[0].state, ReviewNoteState::Sent);
        assert_eq!(notes[0].sent_at, Some(99));
        assert_eq!(notes[0].created_at, 10, "作った時刻は上書きで変えない");
        assert_eq!(notes[0].updated_at, 30);
        assert_eq!(storage.load_review_notes("task-2").unwrap().len(), 1);
        assert!(storage.load_review_notes("none").unwrap().is_empty());
        assert_eq!(
            ReviewNoteState::from_str_lossy("??"),
            ReviewNoteState::Unsent
        );
        drop(storage);
        let _ = std::fs::remove_file(&path);
    }

    /// R03: 更新が逆順で届いても、新しい `updated_at` の本文・状態が残る。
    #[test]
    fn review_note_updates_never_go_back_in_time() {
        let path = temp_db("review_notes_order");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).expect("DB を開ける");
        let version = |body: &str, state: ReviewNoteState, updated_at: i64| ReviewNoteRecord {
            id: "a".to_string(),
            scope: "task-1".to_string(),
            target_kind: "diff_lines".to_string(),
            target: "{}".to_string(),
            body: body.to_string(),
            state,
            sent_at: None,
            created_at: 1,
            updated_at,
        };
        storage
            .upsert_review_note(&version("新しい本文", ReviewNoteState::Resolved, 30))
            .unwrap();
        // 先に書いたはずの古い版が後から届く。
        storage
            .upsert_review_note(&version("古い本文", ReviewNoteState::Unsent, 20))
            .unwrap();
        let notes = storage.load_review_notes("task-1").unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].body, "新しい本文");
        assert_eq!(notes[0].state, ReviewNoteState::Resolved);
        assert_eq!(notes[0].updated_at, 30);
        // 同じ時刻の書き直しは通す（同じ ms の連続編集を落とさない）。
        storage
            .upsert_review_note(&version("同じ時刻の本文", ReviewNoteState::Resolved, 30))
            .unwrap();
        assert_eq!(
            storage.load_review_notes("task-1").unwrap()[0].body,
            "同じ時刻の本文"
        );
        drop(storage);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn hot_exit_round_trip() {
        let path = temp_db("roundtrip");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).expect("DB を開ける");

        let file_a = PathBuf::from("/tmp/a.rs");
        let file_b = PathBuf::from("/tmp/b.rs");
        storage
            .save_hot_exit("local", &file_a, "content A")
            .unwrap();
        storage
            .save_hot_exit("local", &file_b, "内容 B（日本語）")
            .unwrap();
        // upsert（同じ scope+path へ上書き）
        storage
            .save_hot_exit("local", &file_a, "content A v2")
            .unwrap();

        let all = storage.load_hot_exit_all().unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(
            all[0],
            (
                "local".to_string(),
                file_a.clone(),
                "content A v2".to_string()
            )
        );
        assert_eq!(
            all[1],
            (
                "local".to_string(),
                file_b.clone(),
                "内容 B（日本語）".to_string()
            )
        );

        storage.remove_hot_exit("local", &file_a).unwrap();
        assert_eq!(storage.load_hot_exit_all().unwrap().len(), 1);

        storage.clear_hot_exit().unwrap();
        assert!(storage.load_hot_exit_all().unwrap().is_empty());

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn hot_exit_scope_isolates_local_and_remote() {
        // 受入（M13）: local と remote の「同じ絶対パス」が衝突せず別々に復元される。
        let path = temp_db("hotexit-scope");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).expect("DB を開ける");

        let same = PathBuf::from("/home/dev/work/sample/src/lib.rs");
        storage
            .save_hot_exit("local", &same, "ローカルの未保存")
            .unwrap();
        storage
            .save_hot_exit("ssh://host/home/dev/work/sample", &same, "リモートの未保存")
            .unwrap();

        let all = storage.load_hot_exit_all().unwrap();
        assert_eq!(all.len(), 2, "同一パスでも scope が違えば別レコード");
        let local = all.iter().find(|(scope, ..)| scope == "local").unwrap();
        let remote = all
            .iter()
            .find(|(scope, ..)| scope.starts_with("ssh://"))
            .unwrap();
        assert_eq!(local.2, "ローカルの未保存");
        assert_eq!(remote.2, "リモートの未保存");

        // 片方（local）だけ消しても remote は残る
        storage.remove_hot_exit("local", &same).unwrap();
        let after = storage.load_hot_exit_all().unwrap();
        assert_eq!(after.len(), 1);
        assert!(after[0].0.starts_with("ssh://"));

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn project_colors_round_trip() {
        let path = temp_db("projectcolors");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();

        // 未登録は None・一括読みは空。
        assert_eq!(
            storage
                .project_color("local", "/Users/d/Work/necoder")
                .unwrap(),
            None
        );
        assert!(storage.load_project_colors().unwrap().is_empty());
        storage
            .set_project_color("local", "/Users/d/Work/necoder", 0xef4444)
            .unwrap();
        storage
            .set_project_color("gpu_box", "/home/dev/proj", 0x3b82f6)
            .unwrap();
        // 同じ path でも scope（ホスト）が違えば別プロジェクト。
        storage
            .set_project_color("gpu_spare", "/home/dev/proj", 0xa855f7)
            .unwrap();
        assert_eq!(
            storage
                .project_color("local", "/Users/d/Work/necoder")
                .unwrap(),
            Some(0xef4444)
        );
        assert_eq!(
            storage.project_color("gpu_box", "/home/dev/proj").unwrap(),
            Some(0x3b82f6)
        );
        assert_eq!(
            storage
                .project_color("gpu_spare", "/home/dev/proj")
                .unwrap(),
            Some(0xa855f7)
        );
        // upsert（同じキーへ上書き）。
        storage
            .set_project_color("local", "/Users/d/Work/necoder", 0x22c55e)
            .unwrap();
        assert_eq!(
            storage
                .project_color("local", "/Users/d/Work/necoder")
                .unwrap(),
            Some(0x22c55e)
        );
        let mut all = storage.load_project_colors().unwrap();
        all.sort();
        assert_eq!(
            all,
            vec![
                (
                    "gpu_box".to_string(),
                    "/home/dev/proj".to_string(),
                    0x3b82f6
                ),
                (
                    "gpu_spare".to_string(),
                    "/home/dev/proj".to_string(),
                    0xa855f7
                ),
                (
                    "local".to_string(),
                    "/Users/d/Work/necoder".to_string(),
                    0x22c55e
                ),
            ]
        );

        // 前回パス（#2d）も同じ DB に持てる（別テーブル・upsert）。
        assert_eq!(storage.host_last_path("gpu_box").unwrap(), None);
        storage
            .set_host_last_path("gpu_box", "/home/dev/proj")
            .unwrap();
        assert_eq!(
            storage.host_last_path("gpu_box").unwrap(),
            Some("/home/dev/proj".to_string())
        );
        storage
            .set_host_last_path("gpu_box", "/home/dev/other")
            .unwrap();
        assert_eq!(
            storage.host_last_path("gpu_box").unwrap(),
            Some("/home/dev/other".to_string())
        );

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn remote_projects_round_trip() {
        let path = temp_db("remote_projects");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();

        // 未登録は空。
        assert!(storage.recent_remote_projects().unwrap().is_empty());
        storage
            .record_remote_project("gpu_box", "/home/dev/proj", "proj")
            .unwrap();
        storage
            .record_remote_project("web_box", "/srv/app", "app")
            .unwrap();
        let recent = storage.recent_remote_projects().unwrap();
        assert_eq!(recent.len(), 2);
        assert!(recent
            .iter()
            .any(|row| row.0 == "gpu_box" && row.1 == "/home/dev/proj" && row.2 == "proj"));
        // 同じ host+path を再記録 → 件数は増えず name だけ更新（upsert）。
        storage
            .record_remote_project("gpu_box", "/home/dev/proj", "proj改名")
            .unwrap();
        let recent2 = storage.recent_remote_projects().unwrap();
        assert_eq!(recent2.len(), 2);
        assert!(recent2
            .iter()
            .any(|row| row.1 == "/home/dev/proj" && row.2 == "proj改名"));

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn local_projects_round_trip_and_forget() {
        let path = temp_db("local_projects");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();

        // 未登録は空。
        assert!(storage.recent_local_projects().unwrap().is_empty());
        storage
            .record_local_project("/Users/d/Work/necoder", "necoder")
            .unwrap();
        storage
            .record_local_project("/Users/d/Work/blog", "blog")
            .unwrap();
        let recent = storage.recent_local_projects().unwrap();
        assert_eq!(recent.len(), 2);
        assert!(recent
            .iter()
            .any(|row| row.0 == "/Users/d/Work/necoder" && row.1 == "necoder"));
        // 同じ path を再記録 → 件数は増えず name/opened_at だけ更新（upsert）。
        storage
            .record_local_project("/Users/d/Work/necoder", "necoder")
            .unwrap();
        let recent2 = storage.recent_local_projects().unwrap();
        assert_eq!(recent2.len(), 2);
        assert!(recent2
            .iter()
            .any(|row| row.0 == "/Users/d/Work/necoder" && row.1 == "necoder"));

        // forget: local スコープは local_projects から消え、remote には触れない。
        storage
            .record_remote_project("dev@box", "/srv/app", "app")
            .unwrap();
        storage
            .forget_recent_project("local", "/Users/d/Work/blog")
            .unwrap();
        let after = storage.recent_local_projects().unwrap();
        assert_eq!(after.len(), 1);
        assert!(!after.iter().any(|row| row.0 == "/Users/d/Work/blog"));
        assert_eq!(storage.recent_remote_projects().unwrap().len(), 1);
        // forget: remote スコープ（host key）は remote_projects から消える。
        storage
            .forget_recent_project("dev@box", "/srv/app")
            .unwrap();
        assert!(storage.recent_remote_projects().unwrap().is_empty());

        let _ = std::fs::remove_file(&path);
    }

    /// ACP セッション id はスレッド単位で往復し、上書きでき、スレッド削除で消える（2026-09-08）。
    #[test]
    fn thread_unseen_marks_survive_reopening_and_follow_thread_deletion() {
        let path = temp_db("thread_unseen");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();
        storage
            .upsert_thread("t1", "設計", 0, "necoder", None, None, None, 0, 0)
            .unwrap();
        assert!(storage.load_unseen_threads().unwrap().is_empty());
        storage.set_thread_unseen("t1", Some(false)).unwrap();
        storage.set_thread_unseen("t1", Some(true)).unwrap(); // 書き直すと終わり方が変わる
        storage.set_thread_unseen("t2", Some(false)).unwrap();
        storage.set_thread_unseen("t2", None).unwrap(); // 見たら行ごと消す
        drop(storage);

        let storage = Storage::open(&path).unwrap();
        assert_eq!(
            storage.load_unseen_threads().unwrap(),
            vec![("t1".to_string(), true)],
            "再起動を越えて残る"
        );
        storage.delete_thread("t1").unwrap();
        assert!(
            storage.load_unseen_threads().unwrap().is_empty(),
            "スレッドを消したら印も消える"
        );
        drop(storage);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn thread_mutes_survive_reopening_and_follow_thread_deletion() {
        let path = temp_db("thread_mutes");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();
        storage
            .upsert_thread("t1", "設計", 0, "necoder", None, None, None, 0, 0)
            .unwrap();
        assert!(storage.load_muted_threads().unwrap().is_empty());
        storage.set_thread_muted("t1", true).unwrap();
        storage.set_thread_muted("t1", true).unwrap(); // 二度押しでも 1 行
        storage.set_thread_muted("t2", true).unwrap();
        storage.set_thread_muted("t2", false).unwrap(); // 解除は行ごと消す
        drop(storage);

        // 開き直しても残る（再起動でミュートが消えていた不具合の受入）。
        let storage = Storage::open(&path).unwrap();
        assert_eq!(
            storage.load_muted_threads().unwrap(),
            vec!["t1".to_string()]
        );
        storage.delete_thread("t1").unwrap();
        assert!(
            storage.load_muted_threads().unwrap().is_empty(),
            "スレッド削除でミュートも消える"
        );
        drop(storage);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn thread_sessions_round_trip_and_follow_thread_deletion() {
        let path = temp_db("thread_sessions");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();
        storage
            .upsert_thread("t1", "設計", 0, "necoder", None, None, None, 0, 0)
            .unwrap();
        assert!(storage.load_thread_sessions().unwrap().is_empty());
        storage.set_thread_session("t1", "sess-old").unwrap();
        storage.set_thread_session("t1", "sess-new").unwrap();
        storage.set_thread_session("t2", "sess-other").unwrap();
        let mut sessions = storage.load_thread_sessions().unwrap();
        sessions.sort();
        assert_eq!(
            sessions,
            vec![
                ("t1".to_string(), "sess-new".to_string()),
                ("t2".to_string(), "sess-other".to_string()),
            ],
            "同じスレッドは最新の id で上書きされる"
        );
        storage.delete_thread("t1").unwrap();
        assert_eq!(
            storage.load_thread_sessions().unwrap(),
            vec![("t2".to_string(), "sess-other".to_string())],
            "スレッド削除でセッション id も消える"
        );
        let _ = std::fs::remove_file(&path);
    }

    /// 手動で付けたスレッド名の印は往復し、外せて、スレッド削除で消える（O2）。
    #[test]
    fn custom_thread_names_round_trip_and_follow_thread_deletion() {
        let path = temp_db("thread_custom_names");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();
        storage
            .upsert_thread("t1", "設計の相談", 0, "necoder", None, None, None, 0, 0)
            .unwrap();
        assert!(storage.load_custom_named_threads().unwrap().is_empty());
        storage.set_thread_name_custom("t1", true).unwrap();
        storage.set_thread_name_custom("t1", true).unwrap();
        storage.set_thread_name_custom("t2", true).unwrap();
        let mut custom = storage.load_custom_named_threads().unwrap();
        custom.sort();
        assert_eq!(custom, vec!["t1".to_string(), "t2".to_string()]);
        storage.set_thread_name_custom("t2", false).unwrap();
        assert_eq!(
            storage.load_custom_named_threads().unwrap(),
            vec!["t1".to_string()]
        );
        storage.delete_thread("t1").unwrap();
        assert!(
            storage.load_custom_named_threads().unwrap().is_empty(),
            "スレッド削除で印も消える"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn thread_chats_round_trip_and_follow_thread_deletion() {
        let path = temp_db("thread_chats");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();
        assert!(storage.load_thread_chats().unwrap().is_empty());

        let dir = "/Users/test/Documents/necoder/2026-09-18 タイマー";
        storage
            .set_thread_chat("c1", Some(dir), &["/work/note.md".into()], &[])
            .unwrap();
        // 置換: 添付が増え、片方に書き込み許可が付いた。フォルダは同じ。
        storage
            .set_thread_chat(
                "c1",
                Some(dir),
                &["/work/note.md".into(), "/work/blog".into()],
                &["/work/blog".into()],
            )
            .unwrap();
        // まだ 1 通も送っていないチャットもピン留めできる（フォルダは無い）。
        storage.set_thread_chat_pinned("c2", true).unwrap();

        let records = storage.load_thread_chats().unwrap();
        assert_eq!(
            records,
            vec![
                ThreadChatRecord {
                    thread_id: "c1".into(),
                    dir: Some(dir.into()),
                    pinned: false,
                    attachments: vec!["/work/note.md".into(), "/work/blog".into()],
                    write_grants: vec!["/work/blog".into()],
                },
                ThreadChatRecord {
                    thread_id: "c2".into(),
                    dir: None,
                    pinned: true,
                    attachments: Vec::new(),
                    write_grants: Vec::new(),
                },
            ]
        );

        // ピン留めはフォルダと添付を動かさない。逆も同じ。
        storage.set_thread_chat_pinned("c1", true).unwrap();
        storage.set_thread_chat("c2", Some("/x"), &[], &[]).unwrap();
        let records = storage.load_thread_chats().unwrap();
        assert!(records[0].pinned && records[0].dir.as_deref() == Some(dir));
        assert!(records[1].pinned && records[1].dir.as_deref() == Some("/x"));

        storage
            .upsert_thread("c1", "タイマー", 0, "necoder:chat", None, None, None, 0, 0)
            .unwrap();
        storage.delete_thread("c1").unwrap();
        let remaining: Vec<String> = storage
            .load_thread_chats()
            .unwrap()
            .into_iter()
            .map(|record| record.thread_id)
            .collect();
        assert_eq!(
            remaining,
            vec!["c2".to_string()],
            "スレッド削除で付帯情報も消える"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn search_turns_finds_the_latest_match_per_thread_within_a_scope() {
        let path = temp_db("search_turns");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();
        for (id, project) in [
            ("c1", "necoder:chat"),
            ("c2", "necoder:chat"),
            ("p1", "necoder"),
        ] {
            storage
                .upsert_thread(id, id, 0, project, None, None, None, 0, 0)
                .unwrap();
        }
        storage
            .insert_turn("c1", "user", "ポモドーロタイマー作って")
            .unwrap();
        storage
            .insert_turn("c1", "agent", "タイマーを作りました")
            .unwrap();
        storage
            .insert_turn("c1", "step", "Write タイマー.html")
            .unwrap();
        storage.insert_turn("c2", "user", "確定申告の経費").unwrap();
        storage
            .insert_turn("p1", "user", "タイマーの crate を足して")
            .unwrap();
        storage
            .insert_turn("c2", "user", "進捗 100% って書きたい")
            .unwrap();

        let hits = storage
            .search_turns("necoder:chat", "タイマー", 10)
            .unwrap();
        assert_eq!(
            hits,
            vec![("c1".to_string(), "タイマーを作りました".to_string())],
            "スコープ外（p1）と、会話ではない行（step）は出ない。1 スレッドは最新の 1 件"
        );
        // `%` は字面として探す（ワイルドカードにならない）。
        let hits = storage.search_turns("necoder:chat", "100%", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].0, "c2");
        assert!(storage.search_turns("necoder:chat", "%", 10).unwrap().len() == 1);

        storage.archive_thread("c1").unwrap();
        assert!(
            storage
                .search_turns("necoder:chat", "タイマー", 10)
                .unwrap()
                .is_empty(),
            "閉じたチャットは検索に出ない"
        );
        let _ = std::fs::remove_file(&path);
    }

    /// 全スレッドの全文検索（O15）: Editor / Fleet / Chat のスコープを横断し、閉じたスレッドも含め、
    /// 1 スレッド 1 件（最新の一致）を一致の新しい順に返す。開く位置の手がかり（turn の id）も付く。
    #[test]
    fn search_thread_turns_spans_every_scope_and_keeps_archived_threads() {
        let path = temp_db("search_thread_turns");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();
        for (id, name, project) in [
            ("editor", "ビルドの修正", "space:necoder"),
            ("fleet", "Task 12", "space:task-12"),
            ("chat", "旅行の相談", "necoder:chat"),
            ("other", "無関係", "space:necoder"),
        ] {
            storage
                .upsert_thread(id, name, 3, project, None, None, None, 0, 0)
                .unwrap();
        }
        storage
            .insert_turn("editor", "user", "rope のバグを直して")
            .unwrap();
        storage
            .insert_turn("editor", "step", "Read rope.rs")
            .unwrap();
        storage
            .insert_turn("editor", "agent", "rope の境界を直しました")
            .unwrap();
        storage
            .insert_turn("fleet", "agent", "Rope の索引を足した")
            .unwrap();
        storage
            .insert_turn("chat", "user", "京都で rope ウェイ？")
            .unwrap();
        storage.insert_turn("other", "user", "関係ない話").unwrap();
        storage.archive_thread("fleet").unwrap();

        let hits = storage.search_thread_turns(None, true, "rope", 10).unwrap();
        let found: Vec<(&str, &str, bool)> = hits
            .iter()
            .map(|hit| (hit.thread_id.as_str(), hit.excerpt.as_str(), hit.archived))
            .collect();
        assert_eq!(
            found,
            vec![
                ("chat", "京都で rope ウェイ？", false),
                ("fleet", "Rope の索引を足した", true),
                ("editor", "rope の境界を直しました", false),
            ],
            "全スコープ・閉じたものも・大文字小文字は問わない・step は本文ではない"
        );
        assert_eq!(hits[2].thread_name, "ビルドの修正");
        assert!(hits[2].thread_created_at > 0);
        assert!(
            hits[2].thread_last_input_at.is_some(),
            "人の入力があるスレッド"
        );
        assert_eq!(hits[1].thread_last_input_at, None, "人の入力が無いスレッド");
        assert_eq!(hits[2].project, "space:necoder");
        assert_eq!(hits[2].color_index, 3);
        assert_eq!(hits[2].role, "agent");
        // 一致した発話より後ろ（その発話を含む）の数 = 開くときに読み込む最小の turn 数。
        assert_eq!(
            storage
                .count_turns_since("editor", hits[2].turn_id)
                .unwrap(),
            1
        );
        let first_editor_turn = hits[2].turn_id - 2;
        assert_eq!(
            storage
                .count_turns_since("editor", first_editor_turn)
                .unwrap(),
            3
        );

        let closed_excluded = storage
            .search_thread_turns(None, false, "rope", 10)
            .unwrap();
        assert!(closed_excluded.iter().all(|hit| hit.thread_id != "fleet"));
        let scoped = storage
            .search_thread_turns(Some("space:necoder"), true, "rope", 10)
            .unwrap();
        assert_eq!(scoped.len(), 1);
        assert_eq!(scoped[0].thread_id, "editor");
        assert_eq!(
            storage
                .search_thread_turns(None, true, "rope", 1)
                .unwrap()
                .len(),
            1,
            "件数の上限が効く"
        );
        let _ = std::fs::remove_file(&path);
    }

    /// 全文検索の上限（O15）: 1 件は一致の周りの抜粋だけ（本文を丸ごと返さない）・件数は頭打ち・
    /// 空の語は何も返さない。
    #[test]
    fn search_thread_turns_returns_bounded_excerpts() {
        let path = temp_db("search_excerpts");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();
        storage
            .upsert_thread("long", "長い会話", 0, "p", None, None, None, 0, 0)
            .unwrap();
        let long = format!("{}Rope の索引{}", "あ".repeat(2_000), "い".repeat(2_000));
        storage.insert_turn("long", "agent", &long).unwrap();
        let hits = storage.search_thread_turns(None, true, "rope", 10).unwrap();
        assert_eq!(hits.len(), 1);
        let excerpt = &hits[0].excerpt;
        assert!(
            excerpt.starts_with('…') && excerpt.ends_with('…'),
            "{excerpt}"
        );
        assert!(excerpt.contains("Rope の索引"), "一致を含む: {excerpt}");
        assert!(
            excerpt.chars().count() as i64 <= SEARCH_EXCERPT_CHARS + 2,
            "抜粋は上限の長さまで: {}",
            excerpt.chars().count()
        );
        assert!(
            excerpt.find("Rope").expect("一致の位置") > 0,
            "一致より少し前から切り出す"
        );

        for number in 0..5 {
            let id = format!("t{number}");
            storage
                .upsert_thread(&id, &id, 0, "p", None, None, None, 0, 0)
                .unwrap();
            storage.insert_turn(&id, "user", "rope の話").unwrap();
        }
        assert_eq!(
            storage
                .search_thread_turns(None, true, "rope", usize::MAX)
                .unwrap()
                .len(),
            6,
            "大きすぎる limit は上限で頭打ち（ここでは全件）"
        );
        assert!(storage
            .search_thread_turns(None, true, "   ", 10)
            .unwrap()
            .is_empty());
        let _ = std::fs::remove_file(&path);
    }

    /// necoder が握るセッション id（O15）: スレッドの行があるものだけ。消せば次は新しい会話になる。
    #[test]
    fn known_sessions_need_a_thread_row_and_can_be_cleared() {
        let path = temp_db("known_sessions");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();
        storage
            .upsert_thread("kept", "kept", 0, "p", None, None, None, 0, 0)
            .unwrap();
        storage.set_thread_session("kept", "session-a").unwrap();
        storage.set_thread_session("orphan", "session-b").unwrap();
        assert_eq!(
            storage.load_known_sessions().unwrap(),
            vec!["session-a".to_string()],
            "スレッドの行が無い id は数えない"
        );
        // 引き継げずに替わった前の会話・新しいセッションで続けた前の会話も「既にある会話」。
        storage.set_thread_session("kept", "session-c").unwrap();
        storage.clear_thread_session("kept").unwrap();
        let mut known = storage.load_known_sessions().unwrap();
        known.sort();
        assert_eq!(
            known,
            vec!["session-a".to_string(), "session-c".to_string()],
            "前の会話 id は残る（一覧に重ねて出さない）"
        );
        assert!(
            storage
                .load_thread_sessions()
                .unwrap()
                .iter()
                .all(|(thread_id, _)| thread_id != "kept"),
            "次は新しい会話で始まる"
        );
        storage.delete_thread("kept").unwrap();
        assert!(storage.load_known_sessions().unwrap().is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn delete_thread_removes_thread_and_turns() {
        let path = temp_db("delete-thread");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();
        storage
            .upsert_thread("seed", "tab色分け", 1, "proj", None, None, None, 0, 200_000)
            .unwrap();
        storage
            .upsert_thread(
                "keep",
                "実スレッド",
                2,
                "proj",
                None,
                None,
                None,
                100,
                200_000,
            )
            .unwrap();
        storage
            .insert_turn("seed", "user", "消える側の turn")
            .unwrap();
        storage.delete_thread("seed").unwrap();
        let names: Vec<String> = storage
            .load_threads()
            .unwrap()
            .into_iter()
            .map(|row| row.1)
            .collect();
        assert_eq!(names, vec!["実スレッド".to_string()]);
        assert!(storage.load_recent_turns("seed", 10).unwrap().is_empty());
    }

    #[test]
    fn threads_and_turns_round_trip() {
        let path = temp_db("threads");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();
        storage
            .upsert_thread(
                "t1",
                "rope設計",
                0,
                "necoder",
                Some("main"),
                Some("Codex"),
                Some("claude"),
                1200,
                200_000,
            )
            .unwrap();
        storage.insert_turn("t1", "user", "1+1は？").unwrap();
        storage.insert_turn("t1", "agent", "2").unwrap();
        storage
            .upsert_thread(
                "t1",
                "rope設計（改名）",
                0,
                "necoder",
                Some("main"),
                Some("Codex"),
                Some("claude"),
                2400,
                200_000,
            )
            .unwrap();
        storage
            .upsert_thread("t2", "別スレッド", 1, "probe", None, None, None, 0, 0)
            .unwrap();

        let threads = storage.load_threads().unwrap();
        assert_eq!(threads.len(), 2);
        // updated_at 降順 = 直近更新の t2 or t1（同時刻あり得るので集合で確認）
        assert!(threads
            .iter()
            .any(|t| t.0 == "t1" && t.1 == "rope設計（改名）" && t.7 == 2400));
        // 時刻の導出（M14）: created_at は正の unix ms・last_input_at は user turn がある t1 だけ Some。
        let t1 = threads.iter().find(|t| t.0 == "t1").unwrap();
        assert_eq!(t1.5.as_deref(), Some("Codex"));
        assert!(t1.9 > 0, "created_at が入る");
        assert!(
            t1.10.is_some(),
            "user turn があるので last_input_at は Some"
        );
        let t2 = threads.iter().find(|t| t.0 == "t2").unwrap();
        assert!(
            t2.10.is_none(),
            "入力の無いスレッドの last_input_at は None"
        );
        let turns = storage.load_recent_turns("t1", 10).unwrap();
        assert_eq!(
            turns,
            vec![
                ("user".to_string(), "1+1は？".to_string()),
                ("agent".to_string(), "2".to_string()),
            ]
        );
        // limit が効く（直近だけ・古い順）
        storage.insert_turn("t1", "user", "3つ目").unwrap();
        let last_two = storage.load_recent_turns("t1", 2).unwrap();
        assert_eq!(last_two[0].1, "2");
        assert_eq!(last_two[1].1, "3つ目");
        // アーカイブで一覧から消える
        storage.archive_thread("t2").unwrap();
        assert_eq!(storage.load_threads().unwrap().len(), 1);
        // 解除で戻る（⌘⇧T / 履歴から開き直した分）
        storage.unarchive_thread("t2").unwrap();
        assert_eq!(storage.load_threads().unwrap().len(), 2);
        storage.archive_thread("t2").unwrap();
        let _ = std::fs::remove_file(&path);
    }

    /// 追記した turn の id で、その行だけを後から書き換えられる（走っている途中で保存したシェルの
    /// 結果を、終わった時に最終の形へ直す・#37）。並びも他の行も変わらない。
    #[test]
    fn a_turn_can_be_rewritten_by_its_id() {
        let path = temp_db("update_turn");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();
        let first = storage.insert_turn("t1", "user", "テストを流して").unwrap();
        let running = storage.insert_turn("t1", "shell", "running").unwrap();
        let after = storage.insert_turn("t1", "agent", "流します").unwrap();
        assert!(first < running && running < after, "id は追記の順に増える");
        storage.update_turn(running, "exited 0").unwrap();
        assert_eq!(
            storage.load_recent_turns("t1", 10).unwrap(),
            vec![
                ("user".to_string(), "テストを流して".to_string()),
                ("shell".to_string(), "exited 0".to_string()),
                ("agent".to_string(), "流します".to_string()),
            ]
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn turns_inserted_together_keep_their_order() {
        let path = temp_db("insert_turns");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();
        let turns: Vec<(String, String)> = (0..300)
            .map(|number| ("agent".to_string(), format!("回答{number}")))
            .collect();
        storage.insert_turns("t1", turns.clone()).unwrap();
        storage.insert_turn("t1", "user", "続き").unwrap();
        let mut expected = turns;
        expected.push(("user".to_string(), "続き".to_string()));
        assert_eq!(storage.load_recent_turns("t1", 1_000).unwrap(), expected);
        let _ = std::fs::remove_file(&path);
    }

    /// ターンごとの使用量（O11）: ローカル日付 × エージェントで集計する。日付の境目はローカルの 0 時
    /// （`offset_ms`）、`since_ms` より前は数えない、コストの無いターンだけの日はコスト `None`。
    /// 報告の無いトークンは NULL で書き、合計に 0 として足さない（報告のあったターンの数を添える・R08）。
    #[test]
    fn turn_usage_is_aggregated_per_local_day_and_agent() {
        let path = temp_db("turn_usage");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();
        const DAY: i64 = 86_400_000;
        const HOUR: i64 = 3_600_000;
        // UTC+9（日本）。UTC の 2026-09-25 16:00 はローカルの 2026-09-26 01:00。
        let offset = 9 * HOUR;
        let day_start_utc = 20_722 * DAY; // 2026-09-26 00:00 UTC
        let record =
            |thread: &str, agent: &str, ended_at: i64, total: Option<u64>, cost: Option<f64>| {
                TurnUsageRecord {
                    thread_id: thread.into(),
                    agent: agent.into(),
                    ended_at,
                    tokens: total.map(|total| TurnTokenCounts {
                        input: total / 2,
                        output: total / 2,
                        total,
                        ..TurnTokenCounts::default()
                    }),
                    cost_usd: cost,
                    session_cost_usd: cost,
                }
            };
        for row in [
            // 集計の範囲外（古い）
            record(
                "t1",
                "Claude Code",
                day_start_utc - 40 * DAY,
                Some(9_999),
                Some(9.0),
            ),
            // ローカル 2026-09-25
            record(
                "t1",
                "Claude Code",
                day_start_utc - 20 * HOUR,
                Some(500),
                None,
            ),
            // ローカル 2026-09-26（UTC では前日の 16:00 と当日の 02:00・02:30）。最後のターンは
            // コストだけでトークンの報告が無い（0 として足さない）。
            record(
                "t1",
                "Claude Code",
                day_start_utc - 8 * HOUR,
                Some(1_000),
                Some(0.25),
            ),
            record(
                "t1",
                "Claude Code",
                day_start_utc + 2 * HOUR,
                Some(3_000),
                Some(0.5),
            ),
            record(
                "t1",
                "Claude Code",
                day_start_utc + 2 * HOUR + HOUR / 2,
                None,
                Some(0.75),
            ),
            record("t2", "Codex", day_start_utc + 3 * HOUR, Some(7_000), None),
            // トークンもコストも報告の無い日（ローカル 2026-09-24 17:00）。
            record("t2", "Codex", day_start_utc - 40 * HOUR, None, None),
        ] {
            storage.record_turn_usage(&row).unwrap();
        }
        let rows = storage
            .daily_usage(day_start_utc - 30 * DAY, offset)
            .unwrap();
        let today = (day_start_utc + offset) / DAY;
        assert_eq!(
            rows,
            vec![
                DailyUsage {
                    day: today,
                    agent: "Claude Code".into(),
                    turns: 3,
                    total_tokens: Some(4_000),
                    token_turns: 2,
                    cost_usd: Some(1.5),
                    cost_turns: 3,
                },
                DailyUsage {
                    day: today,
                    agent: "Codex".into(),
                    turns: 1,
                    total_tokens: Some(7_000),
                    token_turns: 1,
                    cost_usd: None,
                    cost_turns: 0,
                },
                DailyUsage {
                    day: today - 1,
                    agent: "Claude Code".into(),
                    turns: 1,
                    total_tokens: Some(500),
                    token_turns: 1,
                    cost_usd: None,
                    cost_turns: 0,
                },
                DailyUsage {
                    day: today - 2,
                    agent: "Codex".into(),
                    turns: 1,
                    total_tokens: None,
                    token_turns: 0,
                    cost_usd: None,
                    cost_turns: 0,
                },
            ]
        );
        // 報告の無いトークンは 0 ではなく NULL のまま残っている（内訳の列も）。
        let unreported = storage
            .run(move |conn| {
                futures::executor::block_on(async {
                    let mut rows = conn
                        .query(
                            "SELECT COUNT(*) FROM turn_usage
                             WHERE total_tokens IS NULL AND input_tokens IS NULL
                               AND output_tokens IS NULL AND cached_read_tokens IS NULL
                               AND cached_write_tokens IS NULL",
                            (),
                        )
                        .await?;
                    let row = rows.next().await?.context("行がある")?;
                    Ok(*row.get_value(0)?.as_integer().context("件数")?)
                })
            })
            .unwrap();
        assert_eq!(unreported, 2);
        // 会話の累計コストの基準: そのスレッドの最後の既知の値（コストの無い行は飛ばす）。
        assert_eq!(storage.last_session_cost("t1").unwrap(), Some(0.75));
        assert_eq!(storage.last_session_cost("t2").unwrap(), None);
        assert_eq!(storage.last_session_cost("none").unwrap(), None);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn task_spaces_and_events_round_trip() {
        let path = temp_db("task_spaces");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();
        let mut task = TaskSpaceRecord {
            id: "space-auth".into(),
            repository_id: "local:/repo/.git".into(),
            root: PathBuf::from("/repo-worktrees/auth"),
            branch: Some("task/auth".into()),
            title: "認証 API".into(),
            kind: SpaceKind::Task,
            phase: TaskPhase::Planned,
            base_oid: Some("abc123".into()),
            head_oid: None,
            result_summary: None,
            depends_on: Vec::new(),
            parent: None,
            created_at: 1,
            updated_at: 1,
        };
        storage.upsert_task_space(&task).unwrap();
        let tasks = storage.load_task_spaces().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].id, task.id);
        assert_eq!(tasks[0].root, task.root);
        assert_eq!(tasks[0].kind, SpaceKind::Task);

        storage
            .append_task_event("space-auth", "agent_spawned", r#"{"agent":"codex"}"#)
            .unwrap();
        task.phase = TaskPhase::Working;
        storage
            .commit_task_transition(&task, r#"{"from":"planned","to":"working"}"#)
            .unwrap();
        let updated = storage.load_task_spaces().unwrap();
        assert_eq!(updated[0].phase, TaskPhase::Working);
        let events = storage.load_task_events("space-auth").unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].kind, "agent_spawned");
        assert_eq!(events[1].kind, "phase_changed");

        // IntegrationSpace は遷移の唯一の入口で拒否される（P0 の domain 規則）。
        let integration = TaskSpaceRecord {
            id: "space-main".into(),
            kind: SpaceKind::Integration,
            branch: None,
            ..task.clone()
        };
        assert!(storage.commit_task_transition(&integration, "{}").is_err());

        // 既存 DB の phase 列 `integration` は kind へ復元される（互換読み出し）。
        storage.upsert_task_space(&integration).unwrap();
        let all = storage.load_task_spaces().unwrap();
        let restored = all.iter().find(|record| record.id == "space-main").unwrap();
        assert_eq!(restored.kind, SpaceKind::Integration);
        let _ = std::fs::remove_file(&path);
    }

    /// O21・A07: 親子は別テーブルに残り、親を知らない書き手（`parent: None` の upsert）は消さない。
    #[test]
    fn task_parents_survive_upserts_that_do_not_know_them() {
        let path = temp_db("task_parents");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();
        let parent = TaskSpaceRecord {
            id: "space-api".into(),
            repository_id: "local:/repo/.git".into(),
            root: PathBuf::from("/repo-worktrees/api"),
            branch: Some("task/api".into()),
            title: "API".into(),
            kind: SpaceKind::Task,
            phase: TaskPhase::Working,
            base_oid: None,
            head_oid: None,
            result_summary: None,
            depends_on: Vec::new(),
            parent: None,
            created_at: 1,
            updated_at: 1,
        };
        let child = TaskSpaceRecord {
            id: "space-api-tests".into(),
            root: PathBuf::from("/repo-worktrees/api-tests"),
            branch: Some("task/api-tests".into()),
            title: "API のテスト".into(),
            parent: Some("space-api".into()),
            ..parent.clone()
        };
        storage.upsert_task_space(&parent).unwrap();
        storage.upsert_task_space(&child).unwrap();
        let parent_of = |storage: &Storage, id: &str| {
            storage
                .load_task_spaces()
                .unwrap()
                .into_iter()
                .find(|record| record.id == id)
                .and_then(|record| record.parent)
        };
        assert_eq!(
            parent_of(&storage, "space-api-tests").as_deref(),
            Some("space-api")
        );
        assert_eq!(parent_of(&storage, "space-api"), None);
        // CLI の更新のように親を知らない upsert は親子を消さない。
        storage
            .upsert_task_space(&TaskSpaceRecord {
                parent: None,
                phase: TaskPhase::ReviewReady,
                ..child.clone()
            })
            .unwrap();
        assert_eq!(
            parent_of(&storage, "space-api-tests").as_deref(),
            Some("space-api")
        );
        storage.set_task_parent("space-api-tests", None).unwrap();
        assert_eq!(parent_of(&storage, "space-api-tests"), None);
        storage
            .set_task_parent("space-api-tests", Some("space-api"))
            .unwrap();
        assert_eq!(
            parent_of(&storage, "space-api-tests").as_deref(),
            Some("space-api")
        );
        let _ = std::fs::remove_file(&path);
    }

    /// Captain の読んだ位置と分解案（FLEET-V2 §5.3 / §5.5）。未読はリポジトリで絞られ、位置は戻らず、
    /// 分解案は二度裁けない（カードの二度押しで worktree を二重に切らない）。
    #[test]
    fn captain_cursor_and_proposals_round_trip() {
        let path = temp_db("captain");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();
        let task = |id: &str, repository: &str, title: &str| TaskSpaceRecord {
            id: id.into(),
            repository_id: repository.into(),
            root: PathBuf::from(format!("/work/{id}")),
            branch: Some(format!("task/{id}")),
            title: title.into(),
            kind: SpaceKind::Task,
            phase: TaskPhase::Planned,
            base_oid: None,
            head_oid: None,
            result_summary: None,
            depends_on: Vec::new(),
            parent: None,
            created_at: 1,
            updated_at: 1,
        };
        storage
            .upsert_task_space(&task("space-a", "repo-a", "rope 設計"))
            .unwrap();
        storage
            .upsert_task_space(&task("space-b", "repo-b", "別リポジトリ"))
            .unwrap();
        assert_eq!(storage.latest_task_event_id().unwrap(), 0);
        let first = storage
            .append_task_event("space-a", "phase_changed", r#"{"phase":"review_ready"}"#)
            .unwrap();
        storage
            .append_task_event("space-b", "phase_changed", r#"{"phase":"failed"}"#)
            .unwrap();
        let human = storage
            .append_task_event("space-a", "human_send", r#"{"text":"テストも"}"#)
            .unwrap();
        assert_eq!(storage.latest_task_event_id().unwrap(), human);

        // 読んだ位置: 無い → 保存 → 戻らない。
        assert_eq!(storage.load_captain_cursor("repo-a").unwrap(), None);
        storage.save_captain_cursor("repo-a", first).unwrap();
        storage.save_captain_cursor("repo-a", 0).unwrap();
        assert_eq!(storage.load_captain_cursor("repo-a").unwrap(), Some(first));

        // 未読はリポジトリで絞られ、Task の題名が付く。
        let unread = storage
            .load_repository_events_since("repo-a", first, 100)
            .unwrap();
        assert_eq!(unread.len(), 1);
        assert_eq!(unread[0].event.kind, "human_send");
        assert_eq!(unread[0].title.as_deref(), Some("rope 設計"));

        // 分解案: 保存すると台帳に captain_proposed が積まれ、同じリポジトリの未読に入る。
        let proposal = CaptainProposalRecord {
            id: "proposal-1".into(),
            repository_id: "repo-a".into(),
            root: PathBuf::from("/work/main"),
            note: Some("実装とテストは 1 本に束ねた".into()),
            tasks: r#"[{"title":"割り算","goal":"divide を足す","done_when":"テストが通る"}]"#
                .into(),
            status: ProposalStatus::Pending,
            outcome: None,
            created_at: 5,
            resolved_at: None,
        };
        storage.insert_captain_proposal(&proposal).unwrap();
        let pending = storage.load_pending_captain_proposals().unwrap();
        assert_eq!(pending, vec![proposal.clone()]);
        let unread = storage
            .load_repository_events_since("repo-a", human, 100)
            .unwrap();
        assert_eq!(unread.len(), 1);
        assert_eq!(unread[0].event.kind, "captain_proposed");
        assert_eq!(unread[0].title, None);
        assert!(storage
            .load_repository_events_since("repo-b", human, 100)
            .unwrap()
            .is_empty());

        // 裁く: 台帳に積まれ、pending から消え、二度目はエラー。
        let resolved = storage
            .resolve_captain_proposal(
                "proposal-1",
                ProposalStatus::Approved,
                r#"{"approved":["割り算"]}"#,
                &[0],
            )
            .unwrap();
        assert!(resolved > human);
        assert!(storage.load_pending_captain_proposals().unwrap().is_empty());
        let twice = storage
            .resolve_captain_proposal("proposal-1", ProposalStatus::Rejected, "{}", &[])
            .expect_err("二度は裁けない");
        assert_eq!(
            twice.downcast_ref::<ProposalNotPending>(),
            Some(&ProposalNotPending {
                id: "proposal-1".into(),
                missing: false
            }),
            "DB の失敗と見分けられる（画面はカードを戻さない）"
        );
        assert!(storage
            .resolve_captain_proposal("proposal-none", ProposalStatus::Approved, "{}", &[0])
            .expect_err("無い案は裁けない")
            .downcast_ref::<ProposalNotPending>()
            .is_some_and(|error| error.missing));
        assert!(storage
            .resolve_captain_proposal("proposal-1", ProposalStatus::Pending, "{}", &[])
            .is_err());
        assert_eq!(
            storage.load_proposal_rows("proposal-1").unwrap(),
            vec![ProposalRowRecord {
                updated_at: storage.load_proposal_rows("proposal-1").unwrap()[0].updated_at,
                ..ProposalRowRecord::waiting("proposal-1", 0)
            }],
            "承認で置いた行だけ（二度目の裁きは行を足さない）"
        );
        assert!(storage
            .load_proposal_rows("proposal-none")
            .unwrap()
            .is_empty());
        let unread = storage
            .load_repository_events_since("repo-a", human, 100)
            .unwrap();
        assert_eq!(
            unread
                .iter()
                .map(|event| event.event.kind.as_str())
                .collect::<Vec<_>>(),
            vec!["captain_proposed", "proposal_approved"]
        );

        // ⚑ 帰属の素材: 種類で Task を引ける。
        storage
            .append_task_event("space-a", "captain_task", r#"{"proposal":"proposal-1"}"#)
            .unwrap();
        assert_eq!(
            storage.load_task_ids_with_event("captain_task").unwrap(),
            vec!["space-a".to_string()]
        );
        let _ = std::fs::remove_file(&path);
    }

    /// 分解案の行の実行記録（R09）: 承認と同じトランザクションで待機の行が置かれ、段ごとに書き進められる。
    /// 登録は 1 トランザクション（Task・遷移・⚑ 帰属・行）で、行が無ければ何も残さない。起動時の読み出しには
    /// 終わっていない行だけが、案と登録した Task の phase と一緒に出る。
    #[test]
    fn proposal_rows_record_each_step_and_only_open_rows_come_back() {
        let path = temp_db("proposal_rows");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();
        let proposal = |id: &str, created_at: i64| CaptainProposalRecord {
            id: id.into(),
            repository_id: "repo-a".into(),
            root: PathBuf::from("/work/main"),
            note: None,
            tasks: r#"[{"title":"rope"},{"title":"README"},{"title":"割り算"}]"#.into(),
            status: ProposalStatus::Pending,
            outcome: None,
            created_at,
            resolved_at: None,
        };
        for (id, created_at) in [("proposal-1", 5), ("proposal-2", 6), ("proposal-3", 7)] {
            storage
                .insert_captain_proposal(&proposal(id, created_at))
                .unwrap();
        }
        storage
            .resolve_captain_proposal("proposal-1", ProposalStatus::Approved, "{}", &[0, 2])
            .unwrap();
        storage
            .resolve_captain_proposal("proposal-2", ProposalStatus::Rejected, "{}", &[])
            .unwrap();
        assert!(
            storage
                .resolve_captain_proposal("proposal-3", ProposalStatus::Rejected, "{}", &[0])
                .is_err(),
            "却下に切る行は付かない"
        );
        assert_eq!(
            storage.load_pending_captain_proposals().unwrap().len(),
            1,
            "断った裁きは何も書かない"
        );
        let rows = storage.load_proposal_rows("proposal-1").unwrap();
        assert_eq!(
            rows.iter()
                .map(|row| (row.row, row.status, row.step))
                .collect::<Vec<_>>(),
            vec![
                (0, ProposalRowStatus::Waiting, ProposalRowStep::Worktree),
                (2, ProposalRowStatus::Waiting, ProposalRowStep::Worktree),
            ],
            "印の付いた行だけ・まだ何も作っていない"
        );
        let open = storage.load_open_proposal_rows().unwrap();
        assert_eq!(open.len(), 2);
        assert_eq!(open[0].proposal.id, "proposal-1");
        assert_eq!(open[0].proposal.repository_id, "repo-a");
        assert_eq!(open[0].task_phase, None);

        // worktree を作る前に、名前と場所を書く。
        let mut first = rows[0].clone();
        first.status = ProposalRowStatus::Creating;
        first.branch = Some("task/rope".into());
        first.target = Some(PathBuf::from("/work/main-worktrees/rope"));
        storage.save_proposal_row(&first).unwrap();
        assert_eq!(
            storage
                .load_proposal_row("proposal-1", 0)
                .unwrap()
                .map(|row| (row.status, row.branch, row.target)),
            Some((
                ProposalRowStatus::Creating,
                Some("task/rope".to_string()),
                Some(PathBuf::from("/work/main-worktrees/rope"))
            ))
        );
        assert!(
            storage
                .save_proposal_row(&ProposalRowRecord::waiting("proposal-1", 1))
                .is_err(),
            "承認で置いていない行は進めない"
        );
        assert!(storage
            .load_proposal_row("proposal-1", 1)
            .unwrap()
            .is_none());

        // 登録: Task・遷移・⚑ 帰属・行を 1 トランザクションで。同じフォルダに前に居た Task の親は外す。
        let task = |id: &str| TaskSpaceRecord {
            id: id.into(),
            repository_id: "repo-a".into(),
            root: PathBuf::from("/work/main-worktrees/rope"),
            branch: Some("task/rope".into()),
            title: "rope".into(),
            kind: SpaceKind::Task,
            phase: TaskPhase::Planned,
            base_oid: None,
            head_oid: None,
            result_summary: None,
            depends_on: Vec::new(),
            parent: None,
            created_at: 1,
            updated_at: 1,
        };
        storage
            .set_task_parent("space-rope", Some("space-old"))
            .unwrap();
        first.step = ProposalRowStep::Spawn;
        first.task_id = Some("space-rope".into());
        storage
            .commit_proposal_row_task(
                &task("space-rope"),
                r#"{"phase":"planned","reason":"task_created"}"#,
                "captain_task",
                r#"{"proposal":"proposal-1","row":0}"#,
                &first,
            )
            .unwrap();
        assert_eq!(
            storage
                .load_task_events("space-rope")
                .unwrap()
                .iter()
                .map(|event| event.kind.as_str())
                .collect::<Vec<_>>(),
            vec!["phase_changed", "captain_task"]
        );
        let registered = storage
            .load_task_spaces()
            .unwrap()
            .into_iter()
            .find(|record| record.id == "space-rope")
            .expect("台帳に載る");
        assert_eq!(registered.parent, None, "前の Task の親を引き継がない");
        assert_eq!(
            storage
                .load_proposal_row("proposal-1", 0)
                .unwrap()
                .map(|row| (row.step, row.task_id)),
            Some((ProposalRowStep::Spawn, Some("space-rope".to_string())))
        );
        // 行が無ければ全部を戻す（Task も出来事も残さない）。
        let ghost = ProposalRowRecord {
            task_id: Some("space-ghost".into()),
            ..ProposalRowRecord::waiting("proposal-1", 1)
        };
        assert!(storage
            .commit_proposal_row_task(&task("space-ghost"), "{}", "captain_task", "{}", &ghost)
            .is_err());
        assert!(storage.load_task_events("space-ghost").unwrap().is_empty());
        assert!(!storage
            .load_task_spaces()
            .unwrap()
            .iter()
            .any(|record| record.id == "space-ghost"));

        // 起動時の読み出しは、登録した Task の phase も返す（片付けた Task の行は呼び手が閉じる）。
        let open = storage.load_open_proposal_rows().unwrap();
        assert_eq!(open[0].task_phase, Some(TaskPhase::Planned));

        // 成功・失敗・やめた: 終わった行は出ない。失敗は理由つきで出る。
        first.status = ProposalRowStatus::Succeeded;
        storage.save_proposal_row(&first).unwrap();
        let mut last = open[1].record.clone();
        last.status = ProposalRowStatus::Failed;
        last.reason = Some("fatal: cannot lock ref".into());
        storage.save_proposal_row(&last).unwrap();
        let open = storage.load_open_proposal_rows().unwrap();
        assert_eq!(
            open.iter()
                .map(|open| (
                    open.record.row,
                    open.record.status,
                    open.record.reason.clone()
                ))
                .collect::<Vec<_>>(),
            vec![(
                2,
                ProposalRowStatus::Failed,
                Some("fatal: cannot lock ref".to_string())
            )]
        );
        // やめる: 終わっていない行だけ閉じる（作り終えた行を古い写しから「やめた」にしない）。
        assert!(!storage.discard_proposal_row("proposal-1", 0).unwrap());
        assert_eq!(
            storage
                .load_proposal_row("proposal-1", 0)
                .unwrap()
                .map(|row| row.status),
            Some(ProposalRowStatus::Succeeded)
        );
        assert!(storage.discard_proposal_row("proposal-1", 2).unwrap());
        assert!(!storage.discard_proposal_row("proposal-1", 2).unwrap());
        assert!(
            !storage.discard_proposal_row("proposal-1", 1).unwrap(),
            "無い行"
        );
        assert!(storage.load_open_proposal_rows().unwrap().is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn load_all_threads_includes_archived() {
        let path = temp_db("all_threads");
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();
        storage
            .upsert_thread(
                "t1",
                "生きてる",
                0,
                "necoder",
                Some("main"),
                Some("Codex"),
                Some("claude"),
                1200,
                200_000,
            )
            .unwrap();
        storage
            .upsert_thread("t2", "閉じた", 1, "probe", None, None, None, 500, 0)
            .unwrap();
        storage.archive_thread("t2").unwrap();
        // load_threads は archived を除外（1 件）。
        assert_eq!(storage.load_threads().unwrap().len(), 1);
        // load_all_threads は archived も含む（履歴ビュー・#5）＝ 2 件。
        let all = storage.load_all_threads().unwrap();
        assert_eq!(all.len(), 2);
        let archived = all.iter().find(|row| row.0 == "t2").expect("t2 が居る");
        assert_eq!(archived.1, "閉じた"); // name
        assert_eq!(archived.5, 500); // tokens_used
        assert!(archived.6, "t2 は archived=true");
        let live = all.iter().find(|row| row.0 == "t1").expect("t1 が居る");
        assert!(!live.6, "t1 は archived=false");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn sha256_matches_known_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn checkpoint_round_trip_with_dedup() {
        let path = temp_db("checkpoint");
        let blobs = std::env::temp_dir().join(format!("necoder_blobs_{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir_all(&blobs);
        let storage = Storage::open(&path).unwrap();

        let a = PathBuf::from("/proj/a.rs");
        let b = PathBuf::from("/proj/b.rs");
        let c = PathBuf::from("/proj/new.rs");
        let id1 = storage
            .save_checkpoint(
                "t1",
                "ターン 1 の前",
                vec![
                    (a.clone(), Some("A v1".to_string())),
                    (b.clone(), Some("B v1".to_string())),
                    (c.clone(), None), // 当時は存在しなかった
                ],
                &blobs,
            )
            .unwrap();
        // 同一内容の再記録 = blob は増えない（重複排除）
        let id2 = storage
            .save_checkpoint(
                "t1",
                "ターン 2 の前",
                vec![(a.clone(), Some("A v1".to_string()))],
                &blobs,
            )
            .unwrap();
        assert!(id2 > id1);
        let blob_count = walkdir_count(&blobs);
        assert_eq!(blob_count, 2, "A v1 と B v1 の 2 blob だけのはず");

        let restored = storage.load_checkpoint(id1, &blobs).unwrap();
        assert_eq!(restored.len(), 3);
        assert!(restored
            .iter()
            .any(|(p, content)| p == &a && content.as_deref() == Some("A v1")));
        assert!(restored
            .iter()
            .any(|(p, content)| p == &c && content.is_none()));

        let list = storage.list_checkpoints("t1").unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].1, "ターン 2 の前"); // 新しい順

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir_all(&blobs);
    }

    fn walkdir_count(dir: &Path) -> usize {
        let mut count = 0;
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                if entry.path().is_dir() {
                    count += walkdir_count(&entry.path());
                } else {
                    count += 1;
                }
            }
        }
        count
    }

    #[test]
    fn survives_reopen_like_a_crash() {
        let path = temp_db("reopen");
        let _ = std::fs::remove_file(&path);
        {
            let storage = Storage::open(&path).expect("DB を開ける");
            storage
                .save_hot_exit("local", &PathBuf::from("/tmp/x.rs"), "unsaved!")
                .unwrap();
        } // drop = プロセス死の代わり（flush されていること）
        let storage = Storage::open(&path).expect("再オープンできる");
        let all = storage.load_hot_exit_all().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].2, "unsaved!");
        let _ = std::fs::remove_file(&path);
    }
}
