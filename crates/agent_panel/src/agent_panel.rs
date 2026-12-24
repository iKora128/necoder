//! agent_panel — 右ドックのエージェントパネル（M4。差別化の本丸）。
//!
//! UI-SPEC §6: スレッド = 固有色のタブ。宛先チップ（スレッド名 + project ⎇ branch）と
//! トークン常時表示は必須要件（`docs/BACKGROUND.md` の痛点が原点）。アクティブスレッドの色が
//! タブ下線・トークンメーター・msg-user 左縁・thinking 左縁・composer 枠・送信ボタン・宛先チップの
//! ドットへ**一斉に貫通**する（= 混戦対策の本体）。
//!
//! composer は [`editor_view::EditorView`] の平坦モードを再利用する（IME・複数カーソル・undo を共通化）。
//! ACP との実接続（session/prompt/stream）は次段（B2）。現状はスレッド構造 + 送信でのユーザー発話追加まで。
//!
//! ## 伸縮テキストの作法（GPUI/taffy の罠・2026-08-09）
//!
//! flex **行**の中で折り返させたい本文には `flex_1()` と `min_w_0()` を**必ずセットで**付ける。
//! ACP のツール名・パス・承認タイトルはエージェント任せで長さの上限が無いため、ここを外すと崩れる。
//!
//! - `min_w_0()` だけ … 幅 0 に潰れて**1 文字ずつ改行**される（行が広い AI 全画面ほど出やすい）
//! - どちらも無し … GPUI のテキストは min-content を max-content と同値で返す＝縮まないので、
//!   パネルの外へはみ出して切れる
//!
//! 実測（AI 全画面・行幅 1364px・同一本文で style だけ変えた比較）:
//! `min_w_0` のみ → **0px × 2540px** / `flex_1` + `min_w_0` → 1260px × 20px / 無指定 → 826px × 20px。

use acp_client::{
    AgentEvent, AgentKind, ConfigCategory, ConfigOption, ConfigValue, ElicitationField,
    PermissionChoice, PermissionDiff, PermissionKind, PlanItem, PlanStatus, SessionCommand,
    SteerOutcome, ToolCallInfo, TurnEnd,
};
mod attention;
mod auto_prompt;
mod background_work;
mod chat;
mod history;
mod idle;
mod link_menu;
mod recipes;
mod remote;
mod search;
mod seat;
mod shell;
pub mod sound;
pub mod usage;

pub use attention::{thread_state_layers, wants_attention, AttentionCounts, StateEdge};
pub use background_work::{AwakeNeed, UnfinishedWork};

/// 画面に出ているスレッドを「見た」とするまでの時間（素通りでは未確認を消さない）。
const VIEW_DWELL: std::time::Duration = std::time::Duration::from_millis(700);
/// 選択ピルのメニューの高さの上限。超えた選択肢（opencode のモデル一覧など）はスクロールで選ぶ。
const SELECTOR_MENU_MAX_HEIGHT: f32 = 320.;
/// 選択ピルのメニューの幅の上限。長い名前は末尾を … で畳む。
const SELECTOR_MENU_MAX_WIDTH: f32 = 320.;
/// composer の選択ピルに出す値の幅の上限。
const SELECTOR_PILL_MAX_WIDTH: f32 = 200.;
/// これより長い選択肢の名前は、畳まれても読めるようツールチップに全文を出す。
const SELECTOR_LABEL_TOOLTIP_CHARS: usize = 36;

pub use chat::{snippet_around, ChatRow};
pub use history::fresh_agent_sessions;
pub use seat::{seat_permission_mode, SeatPolicy};
// 履歴ビュー（O15）が一覧の会話を扱うための再輸出（workspace は acp_client の型を直接持たない）。
pub use acp_client::history::{AgentSessionSummary, SessionListing};
// 管制（P3）が許可ボタンの種類を見分けるための再輸出（workspace は acp_client を直接知らない）。
pub use acp_client::PermissionKind as AgentPermissionKind;

/// 既定 Agent の oneshot テンプレート（workspace の編隊総括・P4 が使う橋渡し。
/// workspace は acp_client を直接知らない）。
pub fn oneshot_template(label: &str) -> Option<&'static str> {
    acp_client::AgentKind::by_label(label).and_then(|kind| kind.oneshot())
}

/// **既定のエージェント**の oneshot テンプレート（タイトル・要約・ブランチ名などの道具役）。
/// 使うエージェントが無い・既定に一発生成の CLI が無いなら `None`（呼び手は機能を黙って省く）。
pub fn default_oneshot_template(cx: &App) -> Option<&'static str> {
    default_oneshot_or_reason(cx).ok()
}

/// 人が頼んだ道具役（コミットメッセージ・⌘I・今日の計画）向け: 既定のエージェントの一発生成テンプレートか、
/// 使えない理由の文（使うエージェントが無い・既定のエージェントに一発生成の CLI が無い）。
pub fn default_oneshot_or_reason(cx: &App) -> Result<&'static str, String> {
    let Some(agent) = settings::default_agent(cx) else {
        return Err(i18n::t!("agent.err_no_agent_enabled"));
    };
    agent
        .builtin()
        .and_then(|kind| kind.oneshot())
        .ok_or_else(|| i18n::t!("agent.oneshot_unsupported", "agent" => agent.label()))
}
use editor_view::{ComposerEvent, EditorView};
use futures::channel::mpsc;
use futures::StreamExt;
use gpui::{
    actions, canvas, div, list, prelude::*, px, relative, svg, Animation, AnimationExt, AnyElement,
    App, Bounds, ClipboardItem, Context, Corners, CursorStyle, ElementId, Entity, ExternalPaths,
    FocusHandle, Focusable, FollowMode, FontWeight, GlobalElementId, HighlightStyle, Hsla,
    InspectorElementId, IntoElement, KeyDownEvent, LayoutId, ListAlignment, ListOffset, ListState,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, RenderImage, ScrollHandle,
    SharedString, StyleRefinement, StyledText, TextLayout, Window,
};
use host::{Host, LocalHost};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use theme_core::{claude_bullet, thread_color, Theme};
use ui::{DraggedFile, Tooltip};

actions!(agent, [SubmitPrompt, CloseActiveThread, FindInTranscript]);

/// ドラッグ中のスレッドタブのゴースト（Chrome 風の並べ替え用。ポインタに追従する小チップ）。
#[derive(Clone)]
struct DraggedThreadTab {
    index: usize,
    name: SharedString,
    color: Hsla,
    theme: Theme,
}

impl Render for DraggedThreadTab {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(12.))
            .py(px(4.))
            .rounded(px(6.))
            .bg(self.theme.bg2)
            .border_1()
            .border_color(self.color)
            .text_size(px(12.))
            .text_color(self.theme.fg0)
            .child(self.name.clone())
    }
}
const THREAD_TABS_HEIGHT: f32 = 34.0;
/// composer 入力欄の高さ。上縁ハンドルのドラッグで [MIN, MAX] にリサイズできる。
/// 既定は ~3 行（固定 68px ＝ ~2 行は「狭すぎ・伸ばせない」、104px ＝ ~4 行は
/// 「若干広い」だった経緯・2026-08-26）。
const COMPOSER_INPUT_DEFAULT: f32 = 86.0;
const COMPOSER_INPUT_MIN: f32 = 46.0;
const COMPOSER_INPUT_MAX: f32 = 420.0;
/// auto-grow 時に内容高へ足す余白（最終行のディセンダとキャレットを切らない）。
const COMPOSER_INPUT_GROW_SLACK: f32 = 8.0;
/// 選択ピルが「まだ値を知らない」ときに出す字（接続前・未選択）。
/// 文言ではなく記号なので `locales` には置かない。
const SELECTOR_UNSET: &str = "—";

/// スレッドの見せ方（explorer の Tree/Columns/Icons と同じ「登録式ビュー」。Bar と List は排他）。
/// Bar = 色付き横タブ（既定）。List = 縦リスト（「チャットのスペース履歴」風・多数でも一望）。
/// プロジェクト⎇ブランチで束ねる Grouped は後続。
#[derive(Clone, Copy, PartialEq)]
enum AgentTabsView {
    Bar,
    List,
}

/// composer 下部の選択ピル種別（Zed のエージェント下部コントロールに倣う）。
#[derive(Debug, Clone, Copy, PartialEq)]
enum Selector {
    Agent,
    Mode,
    Model,
    Effort,
}

impl Selector {
    /// この選択を `agent_config_defaults[agent_id]` のどのキーに覚えるか。
    ///
    /// **キーは necoder の区分（Model/Effort/Mode）、値はエージェントの value_id** という組み合わせ。
    /// エージェント側の `config_id` を鍵にしない理由は、鍵は接続前にも引けなければならないから
    /// （権限モードは `session/new` の時点で渡す必要がある）。値の方は必ず広告の綴りをそのまま持つ。
    fn config_id(self) -> Option<&'static str> {
        match self {
            Selector::Agent => None,
            Selector::Mode => Some("mode"),
            Selector::Model => Some("model"),
            Selector::Effort => Some("effort"),
        }
    }
}

/// セレクタのドロップダウン 1 行。
///
/// `value` は **ACP が広告した value_id**（`opus[1m]` や `xhigh`）。保存・比較・エージェントへの送信は
/// すべてこれだけを使う。`label` は描画専用（`Opus (1M context)`）で、保存も比較も絶対にしない。
/// 2 つを 1 本の文字列に潰したのが「毎回モデルが戻る」不具合の原因だった（DECISIONS 2026-09-09）。
#[derive(Clone, PartialEq)]
struct SelectorChoice {
    value: SharedString,
    label: SharedString,
}

/// transcript の 1 エントリ（VSCode Claude Code 拡張のトランスクリプトを踏襲）。
#[derive(serde::Serialize, serde::Deserialize)]
enum Entry {
    /// ユーザー発話（bg2 箱・左縁スレッド色）。
    User(SharedString),
    /// necoder の知らせ（人ではなく necoder が書いて送った発話・`auto_prompt.rs`）。エージェントには
    /// user ターンとして届くが、人の発話とは別に保存し、灰色のカードで描く。
    AutoPrompt(auto_prompt::AutoPrompt),
    /// 思考（常時展開・斜体）。
    Thinking(SharedString),
    /// ステップ（⏺ ツール名 + 引数 → ⎿ 結果）。Edit は before/after 差分、Bash 等は出力を持てる。
    Step {
        /// ACP の相関 ID（`ToolCallUpdate` で出力/差分を後追い反映するため）。復元/デモでは None。
        id: Option<SharedString>,
        tool: SharedString,
        args: SharedString,
        result: Option<SharedString>,
        /// `result` を丸める前の行数（畳んだ要約に出す元の大きさ。結果なしは 0）。
        /// 丸めた本文から数え直すと、畳みが実際より小さい数を出してしまう。
        result_lines: usize,
        /// ファイル編集の before/after（Edit 系。空なら差分表示なし）。
        diffs: Vec<PermissionDiff>,
        /// サブエージェントの手順なら、親（Task / Agent ツール）の Step の `id`（O17）。
        /// transcript には親の下に畳んで出す（それ自体の行は描かない）。親が transcript に居る時だけ
        /// 付ける（居なければ普通の手順として出す）。復元した Step は id が無いので付かない。
        parent: Option<SharedString>,
    },
    /// エージェントの本文（結論など）。
    Agent(SharedString),
    /// checkpoint（この時点へ戻せる・M12-2）。承認直前の変更前内容が blob に入っている。
    Checkpoint { id: i64, label: SharedString },
    /// 会話の区切りの知らせ（O15）: 「以前の N 件は省略」（再生した履歴の頭）・「新しいセッションで
    /// 続けています」。会話の本文ではない＝全文検索・引き継ぎの前置き・digest に入れない。
    Notice(SharedString),
    /// composer の先頭の `!` で人が走らせたシェルコマンド（`! <コマンド>` → `⎿ 出力`・#37・`shell.rs`）。
    /// モデルのターンではない。結果は次のプロンプトに添える。
    Shell(Box<shell::ShellRun>),
}

/// message rail（O17）に印を出すのは、ユーザーの発話がこの数以上ある時だけ（少なければ一覧で足りる）。
const MESSAGE_RAIL_MIN_PROMPTS: usize = 3;

/// message rail の印 1 つ（ユーザーの発話 1 つ）。
#[derive(Debug, Clone, PartialEq)]
struct RailMark {
    /// transcript のエントリの添字（押すとここへ動く）。
    entry: usize,
    /// rail の上端からの位置（0..=1・エントリの並びで割る。高さは測らない＝近似）。
    position: f32,
    /// いま読んでいる指示（ビューポートの先頭にかかっている・直前の発話）。
    current: bool,
}

/// message rail の印（O17）。ユーザーの発話が [`MESSAGE_RAIL_MIN_PROMPTS`] 未満なら空。
fn message_rail_marks(entries: &[Entry], top_item: usize) -> Vec<RailMark> {
    let prompts: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| matches!(entry, Entry::User(_)))
        .map(|(index, _)| index)
        .collect();
    if prompts.len() < MESSAGE_RAIL_MIN_PROMPTS {
        return Vec::new();
    }
    let last = entries.len().saturating_sub(1).max(1) as f32;
    let current = prompts
        .iter()
        .rev()
        .find(|entry| **entry <= top_item)
        .copied();
    prompts
        .into_iter()
        .map(|entry| RailMark {
            entry,
            position: entry as f32 / last,
            current: Some(entry) == current,
        })
        .collect()
}

/// 現在ビューポートの先頭より前にある、もっとも近いユーザー発話を返す。
/// transcript の直下は `Entry` と同じ順なので、返した index をそのまま `ScrollHandle` に渡せる。
fn previous_user_entry_index(entries: &[Entry], top_item: usize) -> Option<usize> {
    entries
        .iter()
        .take(top_item.min(entries.len()))
        .rposition(|entry| matches!(entry, Entry::User(_)))
}

/// 固定プロンプトに出すユーザー発話。ビューポート先頭にかかっている回答を求めた指示を返す。
/// 先頭のユーザー発話が上端で欠けていればその発話を、上端ちょうどに揃っていれば 1 つ前を返す。
/// 発話が先頭を通るたびに帯が消えると、帯の高さぶん transcript が上下に揺れるため、帯を消すのは
/// 会話の先頭まで戻ったときだけにする。
fn pinned_user_entry_index(entries: &[Entry], top: ListOffset) -> Option<usize> {
    if top.offset_in_item > px(0.) && matches!(entries.get(top.item_ix), Some(Entry::User(_))) {
        return Some(top.item_ix);
    }
    previous_user_entry_index(entries, top.item_ix)
}

/// transcript の選択可能リージョンの同一性（エントリ index, そのエントリ内の連番）。
/// タプル順 = 画面の上から下の順。1 エントリが markdown で複数ブロックに割れても選択が
/// 破綻しないよう、エントリ index だけでなくブロックの連番まで見る。
///
/// **登録順ではない**のが肝: `list` は可視範囲だけを描く代わりに、可視外のエントリも
/// 高さを知るために「計測だけ」描く。しかも末尾追従中は下から上へ向かって描くので、
/// 登録順は画面順と一致しない（2026-09-11 のクラッシュの原因）。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
struct RegionId {
    /// transcript item（= エントリ）の index。
    item: usize,
    /// そのエントリの中で積まれた順（markdown のブロックごとに 1 つ）。
    sub: usize,
}

/// transcript の選択可能リージョン（毎フレーム再構築・M13）。
/// transcript の 1 リンク（描画時に確定した byte 範囲 + 解決済みの行き先）。
///
/// 検出は `ui::links`（ターミナルと共有）だが、**リンクにするかはここで決める**: 実測では
/// パスらしきトークンの 8 割が `0.5` / `v0.1.17` / `ja/en` のような非パスなので、
/// プロジェクト索引か実在で解決できたものだけを下線にする（2026-09-16・JOURNAL）。
#[derive(Clone, PartialEq, Eq, Debug)]
struct TranscriptLink {
    range: Range<usize>,
    destination: LinkDestination,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum LinkDestination {
    /// OS 既定のブラウザへ。
    Url(SharedString),
    /// necoder で開く（`line`/`column` は 1 始まり）。
    File {
        path: PathBuf,
        line: Option<u32>,
        column: Option<u32>,
    },
}

/// ブロック本文 hash → 解決済みリンク列の小さな LRU（描画毎の再走査と再解決を避ける）。
#[derive(Default)]
struct TranscriptLinkCache {
    items: HashMap<ContentCacheKey, (SharedString, Rc<Vec<TranscriptLink>>)>,
    order: VecDeque<ContentCacheKey>,
}

impl TranscriptLinkCache {
    const CAPACITY: usize = 256;
}

struct SelectableRegion {
    /// 画面上の位置で決まる同一性。選択範囲の前後はこの順で比べる。
    id: RegionId,
    /// 表示テキストそのもの（コピーはここから切る。offset はこのテキスト基準）。
    text: SharedString,
    /// hash cache 上の永続 View。hit test 時に最新の TextLayout を読む。
    styled: Entity<CachedStyledTextView>,
    /// **実際に描かれた**矩形（paint 時に記録）。`None` = このフレームでは画面に出ていない
    /// （＝ `list` の計測専用パスで積まれただけ）。ヒットテストはこれを持つものだけを見る。
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// このリージョンの中のリンク（byte 範囲はこのテキスト基準）。クリックのヒットテストに使う。
    links: Rc<Vec<TranscriptLink>>,
}

/// 積まれたリージョンを**画面順（id 順）**に並べた index 列。同じ id が二度積まれた場合
/// （`list` は request_layout の計測と prepaint の描画で同じエントリを二度描く）は、
/// 描かれた方を残して 1 つに畳む。
fn ordered_region_indices(regions: &[SelectableRegion]) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..regions.len()).collect();
    // 同じ id では bounds を持つ（= 描かれた）方を先に置き、後続を dedup で落とす。
    indices.sort_by_key(|&index| (regions[index].id, regions[index].bounds.get().is_none()));
    indices.dedup_by_key(|&mut index| regions[index].id);
    indices
}

/// 子（選択可能テキスト）が**実際に描かれた**矩形を記録するだけの通し要素。レイアウトは子の
/// `LayoutId` をそのまま返すので、挟んでも折り返しも見た目も変わらない。`list` の計測専用パスは
/// prepaint も paint も通らないので、この記録の有無が「画面に出ているか」の判定になる。
/// prepaint ではなく paint で記録するのは、autoscroll のやり直しで prepaint が巻き戻される
/// ことがあるため（`window.transact`）。
struct RecordedBounds {
    child: AnyElement,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl Element for RecordedBounds {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
        self.bounds.set(Some(bounds));
    }
}

impl IntoElement for RecordedBounds {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct SyntaxCacheKey {
    language: lang::LanguageId,
    content_hash: u64,
    len: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ContentCacheKey {
    content_hash: u64,
    len: usize,
}

fn content_cache_key(text: &str) -> ContentCacheKey {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    ContentCacheKey {
        content_hash: hasher.finish(),
        len: text.len(),
    }
}

// 各描画キャッシュは件数に加えて入力本文の合計も制限する。解析木・レイアウトの
// ヒープ実測値ではないが、ストリームの長い接頭辞を数百世代抱える増幅を防ぐ。
const TRANSCRIPT_CACHE_SOURCE_BYTES: usize = 512 * 1024;

/// CommonMark の解析結果を本文 hash で再利用する小さな LRU。ストリーム途中の断片も上限で
/// 古いものから捨てるため、長いターンでもキャッシュが無制限に増えない。
#[derive(Default)]
struct MarkdownBlockCache {
    blocks: HashMap<ContentCacheKey, (SharedString, Arc<Vec<markdown::Block>>)>,
    order: VecDeque<ContentCacheKey>,
}

impl MarkdownBlockCache {
    const CAPACITY: usize = 192;

    fn parse(&mut self, text: &str) -> Arc<Vec<markdown::Block>> {
        let key = content_cache_key(text);
        if let Some((source, blocks)) = self.blocks.get(&key) {
            if source.as_ref() == text {
                return blocks.clone();
            }
        }
        let blocks = Arc::new(markdown::parse(text));
        if text.len() > TRANSCRIPT_CACHE_SOURCE_BYTES {
            return blocks;
        }
        while self.order.len() >= Self::CAPACITY
            || self.order.iter().map(|key| key.len).sum::<usize>() + text.len()
                > TRANSCRIPT_CACHE_SOURCE_BYTES
        {
            if let Some(expired) = self.order.pop_front() {
                self.blocks.remove(&expired);
            }
        }
        self.order.push_back(key);
        self.blocks
            .insert(key, (SharedString::from(text.to_owned()), blocks.clone()));
        blocks
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct StyledTextCacheKey {
    content: ContentCacheKey,
    styles_hash: u64,
    styles_len: usize,
    /// 可視範囲や描画順が変わっても本文のレイアウトを再利用する。
    region: RegionId,
    /// List は同じリージョンを計測用と描画用に組むことがある。
    /// 同一フレームで同じ View を二度使わないよう、そのリージョン内だけで数える。
    occurrence: usize,
}

/// 本文 hash ごとの独立 View。Entity の Render cache に `StyledText` と shape/wrap 済み layout が
/// 残るため、親 transcript が1Hz表示などで再描画されても本文 Entity は再構築されない。
struct CachedStyledTextView {
    text: SharedString,
    base_highlights: Vec<(Range<usize>, HighlightStyle)>,
    selection: Option<(Range<usize>, HighlightStyle)>,
    layout: TextLayout,
}

impl CachedStyledTextView {
    fn set_selection(
        &mut self,
        selection: Option<(Range<usize>, HighlightStyle)>,
        cx: &mut Context<Self>,
    ) {
        if self.selection == selection {
            return;
        }
        self.selection = selection;
        cx.notify();
    }
}

impl Render for CachedStyledTextView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let highlights = snap_highlights_to_char_boundaries(
            &self.text,
            gpui::combine_highlights(self.base_highlights.clone(), self.selection.clone())
                .collect(),
        );
        let mut styled = StyledText::new(self.text.clone());
        if !highlights.is_empty() {
            styled = styled.with_highlights(highlights);
        }
        self.layout = styled.layout().clone();
        styled
    }
}

#[derive(Default)]
struct StyledTextEntityCache {
    items: HashMap<
        StyledTextCacheKey,
        (
            SharedString,
            Vec<(Range<usize>, HighlightStyle)>,
            Entity<CachedStyledTextView>,
        ),
    >,
    order: VecDeque<StyledTextCacheKey>,
    /// フレームごとにクリアする。同じ項目の重複計測だけを区別し、他の項目の出入りには依存しない。
    occurrences: HashMap<RegionId, usize>,
}

impl StyledTextEntityCache {
    const CAPACITY: usize = 512;
}

/// 生成中の本文で「今ここまで打った」接頭辞（先頭 `reveal` 文字）。全部見えていれば元の
/// `SharedString` をそのまま返し（clone だけで再確保しない）、途中なら char 単位で切る。
fn revealed_prefix(text: &SharedString, reveal: usize) -> SharedString {
    if reveal >= text.chars().count() {
        text.clone()
    } else {
        text.chars().take(reveal).collect::<String>().into()
    }
}

/// `index` 以下で最も近い UTF-8 文字境界（内側へ丸める）。
fn floor_char_boundary(text: &str, mut index: usize) -> usize {
    if index >= text.len() {
        return text.len();
    }
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// `index` 以上で最も近い UTF-8 文字境界（内側へ丸める）。
fn ceil_char_boundary(text: &str, mut index: usize) -> usize {
    let len = text.len();
    if index >= len {
        return len;
    }
    while index < len && !text.is_char_boundary(index) {
        index += 1;
    }
    index
}

/// gpui の `compute_runs`→`layout_line` は run 境界が本文の UTF-8 文字境界に乗らない/範囲外だと
/// `split_at` でプロセスごと abort する（release では `compute_runs` の `debug_assert` が効かない）。
/// ハイライトの由来（tree-sitter / markdown / 描画をまたいで再利用される選択オフセット）が本文と
/// 完全一致する保証を全経路で持てないため、gpui へ渡す直前にここで各 run の端点を内側の文字境界へ
/// 丸め（start は次境界・end は前境界へ）、潰れた/範囲外の run は捨てる。gpui は AGPL 対象外の
/// pinned 依存で改変できないため、防御はこの seam に置く。
fn snap_highlights_to_char_boundaries(
    text: &str,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let len = text.len();
    highlights
        .into_iter()
        .filter_map(|(range, style)| {
            let start = ceil_char_boundary(text, range.start.min(len));
            let end = floor_char_boundary(text, range.end.min(len));
            (start < end).then_some((start..end, style))
        })
        .collect()
}

/// ACP の再描画（ストリーム・マスコット時計）で同じコードを再解析しないための小さな LRU。
/// Query/grammar 自体も言語ごとに 1 回だけ構築する。
enum CachedSyntaxHighlighter {
    Standard(lang::Highlighter),
    Markdown(lang::IncrementalHighlighter),
}

impl CachedSyntaxHighlighter {
    fn new(language: lang::LanguageId) -> Option<Self> {
        if language == lang::LanguageId::Markdown {
            lang::IncrementalHighlighter::for_language(language).map(Self::Markdown)
        } else {
            lang::Highlighter::for_language(language).map(Self::Standard)
        }
    }

    fn highlight(&mut self, text: &str) -> Vec<lang::HighlightSpan> {
        match self {
            Self::Standard(highlighter) => highlighter.highlight(text),
            Self::Markdown(highlighter) => {
                highlighter.reparse_full(text);
                highlighter.spans(text, 0..text.len())
            }
        }
    }
}

#[derive(Default)]
struct SyntaxHighlightCache {
    highlighters: HashMap<lang::LanguageId, CachedSyntaxHighlighter>,
    spans: HashMap<SyntaxCacheKey, Vec<lang::HighlightSpan>>,
    order: VecDeque<SyntaxCacheKey>,
}

impl SyntaxHighlightCache {
    const CAPACITY: usize = 256;

    fn highlight(&mut self, language: lang::LanguageId, text: &str) -> Vec<lang::HighlightSpan> {
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        let key = SyntaxCacheKey {
            language,
            content_hash: hasher.finish(),
            len: text.len(),
        };
        if let Some(spans) = self.spans.get(&key) {
            return spans.clone();
        }
        if !self.highlighters.contains_key(&language) {
            let Some(highlighter) = CachedSyntaxHighlighter::new(language) else {
                return Vec::new();
            };
            self.highlighters.insert(language, highlighter);
        }
        let spans = self
            .highlighters
            .get_mut(&language)
            .map(|highlighter| highlighter.highlight(text))
            .unwrap_or_default();
        let span_bytes = spans.capacity() * std::mem::size_of::<lang::HighlightSpan>();
        const SPAN_BYTES: usize = 2 * 1024 * 1024;
        if span_bytes > SPAN_BYTES {
            return spans;
        }
        while self.order.len() >= Self::CAPACITY
            || self
                .spans
                .values()
                .map(|spans| spans.capacity() * std::mem::size_of::<lang::HighlightSpan>())
                .sum::<usize>()
                + span_bytes
                > SPAN_BYTES
        {
            if let Some(expired) = self.order.pop_front() {
                self.spans.remove(&expired);
            }
        }
        self.order.push_back(key);
        self.spans.insert(key, spans.clone());
        spans
    }
}

/// transcript ドラッグ選択の 1 点（リージョン id, リージョン内 byte）。タプル順で比較 =
/// 画面の上から下の順（`RegionId` が画面順なので、登録順が入れ替わっても前後がぶれない）。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct TranscriptPoint {
    region: RegionId,
    offset: usize,
}

/// transcript のドラッグ選択（エントリ跨ぎ・M13）。GPUI に選択プリミティブが無いため自前:
/// StyledText の `TextLayout::index_for_position` でヒットテストし、選択は highlight 背景で描く。
struct TranscriptSelection {
    start: TranscriptPoint,
    end: TranscriptPoint,
    selecting: bool,
}

impl TranscriptSelection {
    fn normalized(&self) -> (TranscriptPoint, TranscriptPoint) {
        if self.start <= self.end {
            (self.start, self.end)
        } else {
            (self.end, self.start)
        }
    }
}

/// `text` の byte `offset` を含む単語の byte 範囲（ダブルクリック選択・2026-08-18）。英数字/`_`/CJK が
/// 語、それ以外と空白が区切り。語の上でなければ空範囲 `(offset, offset)`。transcript の region は
/// Rope でなく `SharedString` なので、`editor_core::word_range_at` の同じ規律を `&str` へ移植した。
fn word_range_in(text: &str, offset: usize) -> (usize, usize) {
    let mut offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let is_word = |character: char| {
        (character.is_alphanumeric() || character == '_') && !character.is_whitespace()
    };
    // キャレットの直前 or 直後が語文字でなければ選択しない（記号や空白の上でのダブルクリック）。
    let after = text[offset..].chars().next();
    let before = text[..offset].chars().next_back();
    if !(after.map(is_word).unwrap_or(false) || before.map(is_word).unwrap_or(false)) {
        return (offset, offset);
    }
    let mut start = offset;
    for character in text[..offset].chars().rev() {
        if is_word(character) {
            start -= character.len_utf8();
        } else {
            break;
        }
    }
    let mut end = offset;
    for character in text[offset..].chars() {
        if is_word(character) {
            end += character.len_utf8();
        } else {
            break;
        }
    }
    (start, end)
}

/// 承認待ちの権限リクエスト（`session/request_permission` を UI で保持する間の状態）。
/// `respond` に選んだ選択肢の添字を送ると acp_client が応答する（このスレッドの当該ターンは
/// それまでブロックしている）。ユーザーが答えるまで composer 上部にカードを出す。
/// エージェントが出した選択肢付き質問（Elicitation）。回答するまで composer 上部に
/// カードを出す（承認カードと同居しない前提。両方来たら承認カードを優先表示）。
struct PendingElicitation {
    remote_id: String,
    /// 質問文（`CreateElicitationRequest.message`）。
    message: SharedString,
    /// 選択式フィールド群（acp_client が非対応フォームを弾いた後のもの）。
    fields: Vec<ElicitationField>,
    /// 各フィールドの現在の選択（field.name → 選んだ値の並び）。単一選択は要素 1 つ、複数選択は
    /// 押すたびに増減する。**全フィールドが答え済み**（選んだ・または自由入力に書いた）になると
    /// 「これで回答」が有効になる。
    selections: std::collections::BTreeMap<String, Vec<String>>,
    /// 自由入力欄（O17）: field.name → 入力欄。Other 欄の付いた質問だけ持つ。
    custom_inputs: std::collections::BTreeMap<String, Entity<EditorView>>,
    /// 自由入力の写し（field.name → 今の文字）。描画と「答えたか」の判定はこちらを読む。
    custom_texts: std::collections::BTreeMap<String, String>,
    /// 回答チャネル。`Some(選択群)`=Accept / `None`=Decline。drop でも Decline。
    respond: mpsc::UnboundedSender<Option<Vec<(String, Vec<String>)>>>,
    /// 質問が来た時刻（要対応の並び = 待ちの長い順・O12）。
    since: std::time::Instant,
    /// 自由入力欄の購読（写しと Enter での確定）。質問と一緒に消える。
    _subscriptions: Vec<gpui::Subscription>,
}

impl PendingElicitation {
    /// 質問カードの状態を作る。Other 欄の付いた質問には自由入力欄（O17）を用意し、入力の写しと
    /// Enter での確定を購読する。`thread_id` は購読から質問のスレッドを引き直す鍵（添字はずれる）。
    fn new(
        thread_id: &str,
        message: String,
        fields: Vec<ElicitationField>,
        respond: mpsc::UnboundedSender<Option<Vec<(String, Vec<String>)>>>,
        theme: &Theme,
        color: Hsla,
        cx: &mut Context<AgentPanel>,
    ) -> Self {
        let mut custom_inputs = std::collections::BTreeMap::new();
        let mut subscriptions = Vec::new();
        for field in fields.iter().filter(|field| field.custom_answer.is_some()) {
            // Enter で確定（IME の変換確定の Enter では Submit を出さない）。
            let input = cx.new(|cx| EditorView::plain(theme.clone(), color, true, cx));
            let (thread, name) = (thread_id.to_string(), field.name.clone());
            subscriptions.push(cx.observe(&input, move |panel, input, cx| {
                let text = input.read(cx).plain_text();
                panel.note_custom_answer(&thread, &name, text, cx);
            }));
            let thread = thread_id.to_string();
            subscriptions.push(cx.subscribe(
                &input,
                move |panel, _input, event: &ComposerEvent, cx| {
                    if matches!(event, ComposerEvent::Submit) {
                        panel.submit_elicitation_from_input(&thread, cx);
                    }
                },
            ));
            custom_inputs.insert(field.name.clone(), input);
        }
        Self {
            remote_id: new_thread_id(),
            message: SharedString::from(message),
            fields,
            selections: std::collections::BTreeMap::new(),
            custom_inputs,
            custom_texts: std::collections::BTreeMap::new(),
            respond,
            since: std::time::Instant::now(),
            _subscriptions: subscriptions,
        }
    }

    /// 自由入力の今の文字（前後の空白を除く・書いていなければ空）。
    fn custom_text(&self, field_name: &str) -> &str {
        self.custom_texts
            .get(field_name)
            .map(|text| text.trim())
            .unwrap_or("")
    }

    /// 質問に答えたか: 選んだ、または自由入力に書いた（O17）。
    fn answered(&self, field: &ElicitationField) -> bool {
        let picked = self
            .selections
            .get(&field.name)
            .is_some_and(|values| !values.is_empty());
        picked || (field.custom_answer.is_some() && !self.custom_text(&field.name).is_empty())
    }

    /// 返す答え。全フィールドが答え済みの時だけ `Some`。選択は選んだ質問だけ、自由入力は書いた
    /// 質問だけ Other 欄の名前で入れる（両方あれば両方。どう読むかはエージェント側が決める）。
    fn answers(&self) -> Option<Vec<(String, Vec<String>)>> {
        if !self.fields.iter().all(|field| self.answered(field)) {
            return None;
        }
        let mut answers = Vec::new();
        for field in &self.fields {
            if let Some(values) = self
                .selections
                .get(&field.name)
                .filter(|values| !values.is_empty())
            {
                answers.push((field.name.clone(), values.clone()));
            }
            let text = self.custom_text(&field.name);
            if let Some(custom_name) = field.custom_answer.as_ref().filter(|_| !text.is_empty()) {
                answers.push((custom_name.clone(), vec![text.to_string()]));
            }
        }
        Some(answers)
    }
}

struct PendingPermission {
    /// 承認要求 1 件の相関キー（要求ごとに新しい値）。リモート応答と Captain の推薦（workspace）を、
    /// 添字を再利用した別の承認へ付けない。
    remote_id: String,
    title: SharedString,
    diffs: Vec<PermissionDiff>,
    /// Diff の無いツール（Bash/Fetch/MCP）の実引数（整形 JSON）。承認カードで逐語表示して
    /// 「何が実行されるか」を必ず見せる（tool poisoning 対策・ACP #1979 / GHSA-f2g4）。
    raw_input: Option<SharedString>,
    options: Vec<PermissionChoice>,
    respond: mpsc::UnboundedSender<usize>,
    /// 承認待ちに入った時刻。マスコットの段階演出に使う（まず祈る→長引くと頬に手であわあわ）。
    since: std::time::Instant,
    /// Chat: 「このチャットでは以後許可」を選んだ時に書き込み許可として覚える添付。
    /// 空でなければ Chat の確認カード（`chat.rs`）。
    chat_grantable: Vec<PathBuf>,
}

/// workspace への通知イベント（トースト・色リンク・statusbar ドット・M12-4/5）。
#[derive(Debug, Clone)]
pub enum PanelEvent {
    /// 人がそのスレッドを見た（画面に出ていて窓が前面）。通知の履歴を既読にし、OS の通知を
    /// 取り下げる。`cleared` = 未確認の印が消えた（バッジと集計を描き直す）。
    ThreadViewed {
        thread_id: SharedString,
        cleared: bool,
    },
    HumanSend {
        thread: SharedString,
        text: String,
    },
    /// 席のスレッドで決まりの漏れ（許可を求めずに編集された）を見つけ、ターンを止めた（FLEET-V2 §5.8-4）。
    SeatViolation {
        thread: SharedString,
        tool: SharedString,
    },
    /// prompt を ACP session へ送る直前。Fleet Task lifecycle の `working` 起点。
    TurnStarted {
        thread: SharedString,
        color: Hsla,
    },
    /// ターン完了（summary = 触ったファイル数・経過秒 / digest = 最後の発言の末尾・P1）。返事の後に
    /// エージェントが自分から動いた分の終わりも、知らせる物はこれで来る（`background_work.rs`）。
    /// `thread_id` はスレッドの永続 id（OS 通知の置き換えの鍵と、押した時の行き先・O12）。
    TurnEnded {
        thread: SharedString,
        thread_id: SharedString,
        color: Hsla,
        summary: SharedString,
        digest: Option<SharedString>,
        /// 終わり方（O12）。OS 通知・窓の中のトーストの言い方を分け、Captain は `Completed` の時だけ
        /// 采配を記録して台帳の読んだ位置を進める（FLEET-V2 §5.3・途中で落ちたら同じ出来事をもう一度渡す）。
        /// 正常 / 中断 / 失敗の意味はこの 1 つに寄せる（完了の真偽を別に持たない）。
        outcome: TurnOutcome,
        /// エージェント別ミュート中（P2）: workspace はトーストを出さない（ニュースには載せる）。
        muted: bool,
        /// 送った文への返事ではなく、エージェントが自分から動いた分の終わり。始まりの `TurnStarted` は
        /// 来ないので、受け手は、その間に人が先へ進めた物（統合した Task など）を戻さない。
        unprompted: bool,
    },
    TurnFailed {
        thread: SharedString,
        thread_id: SharedString,
        color: Hsla,
        message: SharedString,
        muted: bool,
    },
    /// 権限待ちで停止中（裏の窓でも気づけるように）。`title` = 何の許可か（digest 素材・P1）。
    /// `thread_index` = このパネル内でのスレッド添字（右下トーストのクリックで当該タブへ飛ぶのに使う）。
    PermissionWaiting {
        thread: SharedString,
        thread_id: SharedString,
        thread_index: usize,
        color: Hsla,
        title: SharedString,
        muted: bool,
    },
    /// 選択肢付きの質問（Elicitation）で停止中（O12）。承認待ちと同じ扱いで知らせる
    /// （以前は音だけで、トースト・statusbar の待ち表示・要対応・バッジのどれにも出なかった）。
    /// `message` = 質問文。
    QuestionWaiting {
        thread: SharedString,
        thread_id: SharedString,
        thread_index: usize,
        color: Hsla,
        message: SharedString,
        muted: bool,
    },
    /// Tier 2 の ✳ 1 行要約が生成できた（P4）。workspace が task_events へキャッシュし
    /// 管制の総括デバウンスを蹴る。**状態は運ばない**（文だけ・状態は事実層が別で流れている）。
    SummaryReady {
        thread: SharedString,
        tier2: SharedString,
    },
    /// 初回ターン後に AI がスレッド名を付けた（#6）。Task 名がプレースホルダのままなら
    /// workspace が Task 名にも引き継ぐ（2026-07-24・タスク命名）。
    ThreadAutoNamed {
        name: SharedString,
    },
    /// transcript のパスリンクをクリックした（M12-17）。行/桁は**1 始まり**のまま渡す
    /// （0 始まりへの変換と「エディタで開くか OS 既定か」の判断は workspace の責務）。
    OpenPathRequest {
        path: PathBuf,
        line: Option<u32>,
        column: Option<u32>,
    },
    /// transcript の URL をクリックした（OS 既定のブラウザへ）。
    OpenUrlRequest {
        url: SharedString,
    },
    /// エージェントの編集を承認した（色リンク用・M12-4）。
    FilesTouched {
        files: Vec<std::path::PathBuf>,
        color: Hsla,
    },
    /// 承認カードの「エディタで開く」（diff レビュー本体化・M12-6）。
    OpenDiffRequest {
        title: String,
        old_text: String,
        new_text: String,
    },
    /// スレッド履歴を開く（ヘッダの履歴ボタン・#5。window が要るので workspace が pending で消化）。
    OpenHistoryRequest,
    /// AI パネルの全画面表示を切り替えたい（ヘッダの ⤢・2026-07-27）。
    /// パネル自身はレイアウトの持ち主ではないので、判断は workspace に委ねる（依存方向を守る）。
    ToggleFullScreenRequest,
    /// ファイルを**プレビュー表示で**開きたい（ツールカードの `▣ プレビュー`・成果物の一覧）。
    OpenPreviewRequest {
        path: PathBuf,
    },
    /// チャットの一覧が変わった（Chat モード。workspace の左の列が描き直す）。
    ChatRowsChanged,
    /// パネルの操作（Enter 送信の切替・ピルの sticky・タブの見せ方）を settings.json へ保存できなかった
    /// （手編集の途中で読めない等・書き手はファイルに触っていない）。トーストは workspace が出す。
    SettingsSaveFailed {
        message: SharedString,
    },
}

/// ターンの終わり方（`PanelEvent::TurnEnded`・O12）。OS 通知の言い方を分ける。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnOutcome {
    /// 最後まで走り切った。
    Completed,
    /// 拒否・キャンセルで止まった。
    Interrupted,
    /// エラーで止まった。
    Failed,
}

/// エージェントスレッドの状態（herdr の 5 状態を necoder 流にマップ・#）。**色相は状態に使わない**
/// （UI-SPEC §1.3「色＝識別」）。ドット/beacon は常にスレッド識別色で、状態は形（リング/グリフ）で見せる。
/// ロールアップ（フッター・レール・⌘O）はこれを最重要（Blocked>Working>Done>Idle）で畳む。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadActivity {
    /// 待機（session あり・ターン無し）。
    Idle,
    /// 実行中（ストリーミング中）。
    Working,
    /// 承認/入力待ちで停止中（ACP がターンを実際にブロック）。
    Blocked,
    /// 直近ターン完了・未確認（見るまで残るラッチ）。`interrupted`＝拒否/キャンセルで終わった。
    Done { interrupted: bool },
}

impl ThreadActivity {
    /// ロールアップの優先度（大きいほど注意を要する）。Blocked > Working > Done > Idle。
    pub fn urgency(self) -> u8 {
        match self {
            ThreadActivity::Idle => 0,
            ThreadActivity::Done { .. } => 1,
            ThreadActivity::Working => 2,
            ThreadActivity::Blocked => 3,
        }
    }

    /// ambient に出す価値がある状態か（Idle は各所に出さない＝静かに保つ）。
    pub fn is_signal(self) -> bool {
        self.urgency() > 0
    }
}

/// 全ウィンドウ横断の「スレッド状態」台帳: worktree root → (スレッド名, 色, 状態)。
/// ⌘O ダッシュボード・フッターのロールアップ・レールのドットが「どこで何が起きているか」を読む（M12-12・#）。
/// 同じ root に複数 ACP があるため、各パネルの状態を集約する。
#[derive(Default)]
pub struct RunningRegistry(
    pub HashMap<std::path::PathBuf, Vec<(SharedString, Hsla, ThreadActivity)>>,
    HashMap<
        gpui::EntityId,
        (
            std::path::PathBuf,
            Vec<(SharedString, Hsla, ThreadActivity)>,
        ),
    >,
);

impl gpui::Global for RunningRegistry {}

impl RunningRegistry {
    fn rebuild(&mut self) {
        self.0.clear();
        for (root, rows) in self.1.values() {
            self.0
                .entry(root.clone())
                .or_default()
                .extend(rows.iter().cloned());
        }
    }
}

/// あるエージェントが広告した選択肢の在庫（モデル・思考量・権限モード）。
///
/// 広告は**スレッド非依存**（同じ `claude-agent-acp` を同じ接続・同じログインで起こせば、どのセッションに
/// 聞いても同じ一覧が返る）。だから 1 度でも受け取ったらパネル内で使い回す — まだセッションが開いていない
/// タブでも、ピルが表示名で出て**押して選べる**（選んだ値は sticky に載り、次に開くセッションへ
/// [`acp_client::SessionPreferences`] で渡る）。捏造ではなく「そのエージェントが実際に広告した物」
/// だけを持つのが要点。鍵は [`StockKey`]: 接続やログインを替えるとモデルの一覧が変わるので、別の接続・
/// 別のログインの一覧を出さない（issue #38 H3）。
#[derive(Default, Clone)]
struct AgentAdvertisement {
    configs: Vec<ConfigOption>,
    modes: Vec<(SharedString, SharedString)>,
}

/// 広告の在庫の鍵（issue #38 H3）: 使用量の鍵（エージェント・動かしている場所・認証の置き場・認証に
/// 関わる env の指紋・接続）+ ログインの指紋（ログインと設定のファイル・`.claude.json` のアカウント）。
/// セッションを立てた時に決めてスレッドに持たせ（[`Thread::stock_key`]）、そのセッションの広告はこの鍵へ
/// 控える。まだセッションの無いタブは、今の設定で立てた時に付く鍵（[`AgentPanel::prospective_stock_key`]）
/// で引く。実行ファイルの版は鍵に入れない（起こす前に解決しないと分からない・版が変われば次のセッションの
/// 広告で入れ替わる）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct StockKey {
    usage: usage::UsageKey,
    /// [`acp_client::connections::login_fingerprint`]（手元だけ。SSH 先は 0）。
    login: u64,
}

/// エージェントごとの在庫のうち、接続やログインでは変わらない物（表示名で持つ）。
#[derive(Default, Clone)]
struct HarnessStock {
    /// slash コマンド一覧（O2）。セッションがまだ開いていないタブの `/` 補完に使う。
    /// 同じパネルのスレッドは宛先（cwd）も同じなので、同じ agent なら一覧もほぼ同じ。
    commands: Vec<acp_client::SlashCommand>,
    /// この agent は会話名を自分で送ってくる（一度でも `TitleChanged` を受け取った）。
    /// 立っていれば necoder 自前の命名（`claude -p` 等）を走らせない（O2）。
    sends_titles: bool,
}

/// セッション先張り（prewarm）を実行するまでの待ち時間。タブを続けて切り替えた時に、
/// **通り過ぎただけのタブの分までエージェントのプロセスを立てない**ための間。
const PREWARM_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

/// 先張りで立てたまま **1 度も使っていない** セッションを、同時に何本まで抱えるか。
///
/// 実測（2026-11-04・本人環境・`footprint`）: 未送信でも 1 本 **約 390MB**（claude 208 + adapter 65 +
/// MCP 1 個につき 115）。つまり「見ただけのタブ」が溜まるほど無駄が積む。2 本にしてあるのは、
/// タブを行き来（A→B→A）しても立て直しが起きない最小の数だから。超えた分は古い順に畳む
/// （畳んでもピルの選択肢は在庫（[`AgentAdvertisement`]）から出続けるので見た目は変わらない）。
const MAX_IDLE_PREWARMED_SESSIONS: usize = 2;

/// herd サイドバー（状態一覧・M14）の 1 スレッド行。`beacons()` のリッチ版で、エージェント種別と
/// トークンも返す。**色相は識別（`color`）、状態は `activity`（形と動き）**で見せる（UI-SPEC §1.3/§11）。
pub struct AgentStatus {
    /// スレッドの永続 id（通知と同じ鍵）。
    pub thread_id: SharedString,
    /// ターンが終わった直後か（完了の瞬間に 1 回だけ光らせる）。
    pub just_finished: bool,
    pub name: SharedString,
    pub color: Hsla,
    pub activity: ThreadActivity,
    /// 話す ACP エージェントのラベル（`agent_badge` でアイコンを引く。既定 "Claude Code"）。
    pub agent: SharedString,
    pub tokens_used: u32,
    pub tokens_max: u32,
    /// スレッドの開始時刻（unix ms）。「いつスタートしたか」を herd 行/編隊セルに出す（M14）。
    pub created_at_ms: i64,
    /// 最後にユーザーが入力した時刻（unix ms・まだ入力が無ければ None）。
    pub last_input_at_ms: Option<i64>,
    /// 人間が最後に頼んだことの原文（`Thread::last_prompt`）。**✳ は付けない**（人間の発話）。
    pub last_prompt: Option<SharedString>,
    /// 遷移スナップショット（Tier 1・決定論・FLEET-CONTROL-PLAN P1）。
    /// Blocked=許可待ちの内容 / Done=最後の発言の末尾 / Failed=エラー文 /
    /// Working=ライブ素材（最新ツール + plan の進行中項目・保存せずその場で合成）。
    pub digest: Option<SharedString>,
    /// plan の完了数 / 総数（plan が無ければ 0/0）。
    pub plan_done: u32,
    pub plan_total: u32,
    /// このスレッドが（承認済み編集で）触ったファイル数（diff stat の代替・軽量）。
    pub files_touched: u32,
    /// 現ターンの経過秒（実行中でなければ None）。
    pub turn_elapsed_secs: Option<u64>,
    /// エージェント別ミュート中か（P2・トースト/完了音を抑止。表示は 🔕）。
    pub muted: bool,
    /// Tier 2 の ✳ 1 行要約（P4・LLM 生成の印＝表示側は ✳ テラコッタを付ける）。
    pub tier2: Option<SharedString>,
}

/// 管制の要対応キュー（P3）が承認カードを組むための素材（`permission_card()` が返す）。
pub struct PermissionCard {
    /// この承認要求の id（要求ごとに新しい値）。Captain の推薦をこの要求にだけ結ぶ（FLEET-V2 §5.5）。
    pub id: SharedString,
    pub title: SharedString,
    /// `(respond へ返す添字, 種別, 表示ラベル)`。
    pub options: Vec<(usize, PermissionKind, SharedString)>,
    pub waited_secs: u64,
    /// 添付 diff のファイル数（「N files」表示用）。
    pub diff_files: usize,
}

/// 要対応（O12）が質問待ちカードを組むための素材（`question_card()` が返す）。
pub struct QuestionCard {
    pub message: SharedString,
    pub waited_secs: u64,
}

/// 1 通の送信の中身（[`AgentPanel::compose_prompt`]）。エージェントへ送る全文と、送れた時に片付ける物。
struct ComposedPrompt {
    /// エージェントへ送る全文（引き継ぎの前置き・添付の `@パス`・スレッドの前置き・`!` の結果 + 本文）。
    text: String,
    /// image ブロックで送る画像（添付のうち画像として読めた物）。
    images: Vec<acp_client::PromptImage>,
    /// 画像として送った添付（送れたら添付から外す・transcript の発話に名前を添える）。
    image_paths: Vec<SharedString>,
    /// 添えた `!` の結果（送れたら渡し済みにする）。
    shell_delivered: Option<Vec<u64>>,
    /// 引き継ぎの前置きを付けた（送れたら捨てる）。
    handoff: bool,
}

/// `/fork` で開く途中のセッション（[`Thread::fork`]）。
struct PendingFork {
    /// fork 元のセッション id。
    source: String,
    /// fork できなかった時に、最初の送信の頭に付ける会話の抜粋。
    fallback: Option<String>,
    /// セッションが開く前に送られた発話。`SessionStarted` で送り、fork が開かなかった時は
    /// `fallback` を頭に付ける。
    held: Option<HeldPrompt>,
}

/// fork の結果を待つ間に預かった送信（[`PendingFork::held`]）。
struct HeldPrompt {
    command: acp_client::SessionCommand,
    /// 通常の送信か（slash コマンドには抜粋を付けない）。
    takes_preamble: bool,
    /// 添えた `!` の結果（送れたら渡し済みにする）。
    shell_delivered: Option<Vec<u64>>,
}

impl HeldPrompt {
    fn prepend(&mut self, preamble: &str) {
        if let acp_client::SessionCommand::Prompt(text)
        | acp_client::SessionCommand::PromptWithImages { text, .. } = &mut self.command
        {
            text.insert_str(0, &format!("{preamble}\n\n"));
        }
    }
}

/// 応答を待っている差し込み（[`Thread::steering`]）。受け取られたら transcript に出して、添付などを
/// 渡し済みにする（[`ComposedPrompt`] の後始末の分だけ持つ）。
struct PendingSteer {
    /// [`SessionCommand::Steer`] の id（結果の [`AgentEvent::Steered`] と突き合わせる）。
    id: u64,
    /// 人が書いた本文（送信待ちの 1 行）。受け取られなかったら送信待ちの先頭へ戻す。
    prompt: String,
    image_paths: Vec<SharedString>,
    shell_delivered: Option<Vec<u64>>,
    handoff: bool,
}

/// transcript に出す人の発話。画像を添えた時は名前を `▦ a.png · b.png` で添える。
fn user_entry_text(prompt: &str, image_paths: &[SharedString]) -> SharedString {
    if image_paths.is_empty() {
        return SharedString::from(prompt.to_string());
    }
    let names: Vec<String> = image_paths
        .iter()
        .map(|path| context_chip_label(path.as_ref()).to_string())
        .collect();
    SharedString::from(format!("{prompt}\n\n▦ {}", names.join(" · ")))
}

/// 進行中のログイン（ACP の `authenticate`）。
#[derive(Clone)]
struct AuthLogin {
    /// 方式の表示名（エージェントが付けた名前）。
    method: String,
    /// エージェントが標準エラーに出したログインの URL。
    url: Option<String>,
}

/// 1 スレッド = 1 会話。固有色を持ち、UI 全体へ貫通する。
struct Thread {
    /// 永続化キー（unix ms + 連番。再起動を跨いで同一・M12-1）。
    id: String,
    name: SharedString,
    color: Hsla,
    running: bool,
    /// 直近ターンが完了して**まだ確認していない**時の終わり方（`Some`＝herdr の Done ラッチ）。
    /// `TurnEnded` で立て、そのスレッドを見た（`switch_thread`）か次のターンを始めた時にクリアする。
    done: Option<TurnEnd>,
    /// `done` を立てた時刻（完了の瞬間に 1 回だけ光らせる。復元した印は `None`）。
    done_at: Option<std::time::Instant>,
    /// DB に書いてある `done`（変わった時だけ書く）。
    persisted_unseen: Option<TurnEnd>,
    /// このターンの開始時刻（経過秒の表示に使う。`None`＝未実行）。
    turn_started_at: Option<std::time::Instant>,
    /// スレッドの開始時刻（unix ms・再起動を跨いで DB の created_at と往復する・M14）。
    created_at_ms: i64,
    /// 最後にユーザーが入力した時刻（unix ms・送信のたびに更新。復元時は最後の user turn から）。
    last_input_at_ms: Option<i64>,
    /// **人間が最後に頼んだこと**（原文・FLEET-V2 §3.2-3 / FLEET-CONTROL-PLAN P1 の残）。
    /// digest が「エージェントが何をしたか」なのに対し、これは「自分が何を頼んだか」。
    /// 並べると N 体並走で**ズレているやつ**が一目で分かる。LLM 生成ではない（人間の発話）ので
    /// 表示側は ✳ を付けない。送信のたびに更新し、復元時は `turns` の最後の user から拾う。
    last_prompt: Option<SharedString>,
    model: SharedString,
    permission_mode: SharedString,
    effort: SharedString,
    /// このスレッドが話す ACP エージェント（ラベル。既定 "Claude Code"＝`AgentKind` の label と一致）。
    agent: SharedString,
    /// 添付コンテキスト（プロジェクト相対パス）。送信時に `@path` として prompt 先頭へ付ける。
    context: Vec<SharedString>,
    /// 未送信の composer 本文。タブは独立した作業面なので、切替時にスレッドごとに退避する。
    draft: String,
    entries: Vec<Entry>,
    tokens_used: u32,
    tokens_max: u32,
    /// 表示用の補間値（`tokens_used` へ滑らかに追従＝カウントアップ演出）。追いついたら停止し idle 0% を保つ。
    tokens_shown: f32,
    /// 常駐 ACP セッションへ指示（prompt / mode 変更）を送るハンドル（初回送信で遅延起動）。`None` = 未起動。
    command_tx: Option<mpsc::UnboundedSender<SessionCommand>>,
    /// エージェントが広告する権限モード `(mode_id, 表示名)` と現在の mode_id（セッション開始後に埋まる）。
    available_modes: Vec<(SharedString, SharedString)>,
    current_mode_id: SharedString,
    /// エージェントが広告する設定オプション（モデル・思考レベル・Fast mode 等）。あれば選択肢を
    /// 実選択肢に置き換え、選択で `session/set_config_option` を送る。
    configs: Vec<ConfigOption>,
    /// モデル・思考量・権限モードの外の設定（Fast mode 等・[`ConfigCategory::Other`]）でこのスレッドが
    /// 望む値（ACP の config_id → 保存形: select は value_id・boolean は `true` / `false`）。sticky から
    /// 載せ、セッションを開いた直後に [`acp_client::SessionPreferences::options`] で合わせる。広告が
    /// 届いた後はエージェントの値を写す（[`adopt_advertised_options`]・使えない等で戻されたら言い返さない）。
    options: BTreeMap<String, String>,
    /// 人が変えて、エージェントの返事（`Configs`）をまだ待っている設定の config_id。ターン中の変更は
    /// ターンが終わるまで送られない（acp_client の deferred）ので、その間は古い値の広告で表示を戻さない。
    options_in_flight: HashSet<String>,
    /// 承認待ちの権限リクエスト（あれば composer 上部にカードを出す）。
    pending_permission: Option<PendingPermission>,
    /// 回答待ちの Elicitation（選択肢付き質問。あれば composer 上部にカードを出す・単一選択のみ）。
    pending_elicitation: Option<PendingElicitation>,
    /// 永続化済みの entries 数（ターンの終わりなどに、ここから先を DB へ追記・M12-1）。
    persisted_entries: usize,
    /// このスレッドが（承認済み編集で）触ったファイル（色リンク・M12-4）。
    touched_files: Vec<std::path::PathBuf>,
    /// エージェントの実行プラン（`SessionUpdate::Plan` の最新全量・M12-9）。
    /// transcript 上部の常設チェックリストに出す。空 = 非表示。
    plan: Vec<PlanItem>,
    /// ユーザーが手動でタブ名を変更したか（true なら AI 自動命名で上書きしない・#4/#6）。
    /// エージェントが送ってくる会話名（`AgentEvent::TitleChanged`）もこれが立っていれば当てない。
    /// 手動改名（改名モーダル・名前で固定するスレッド）の分は DB にも印を残す（再起動後も守る）。
    name_is_custom: bool,
    /// エージェントが使える slash コマンド（`AgentEvent::Commands` の最新の全量・O2）。
    /// composer の `/` 補完の候補。まだ届いていなければ空（同じ agent の在庫で代用する）。
    commands: Vec<acp_client::SlashCommand>,
    /// エージェントが追っている目標（`/goal`・`AgentEvent::GoalChanged`）。composer の上に 1 行で出す。
    /// 保存しない（エージェント側の状態の写し。再開すれば送り直される）。
    goal: Option<acp_client::AgentGoal>,
    /// このエージェントが受ける目標への操作（一時停止 / 再開 / 取り消す・O17）。セッションが開いた
    /// 直後に届く。空 = 操作できない（目標の行は見せるだけ）。
    goal_actions: Vec<acp_client::GoalAction>,
    /// 遷移スナップショット（Tier 1・FLEET-CONTROL-PLAN P1）。**状態遷移時のみ**更新する:
    /// PermissionRequest→許可待ちの内容 / TurnEnded→最終発言の末尾 / Failed→エラー文。
    /// Working 中は保存せず `live_digest()` を流す（生成不要・無料）。
    digest: Option<SharedString>,
    /// エージェント別ミュート（P2）: true の間このスレッドのトースト/完了音を出さない。
    /// ニュースフィードには**載る**（見えるが鳴らない・herd 行の 🔕 で切替）。
    muted: bool,
    /// Tier 2 遷移スナップショット（✳ 1 行要約・P4）: Done/Failed 遷移の数秒後に oneshot が埋める。
    /// **状態を上書きしない**（状態と数字は事実層・これは添える文）。新しいターン開始でクリア。
    tier2: Option<SharedString>,
    /// 生成中に積んだ送信待ちの prompt（キュー・FIFO）。ターン完了で先頭から自動フラッシュする。
    /// 行の「今すぐ」は、差し込める相手なら実行中のターンへ差し込み（[`Self::steering`]）、そうで
    /// なければ中断してから先頭として送る（[`AgentPanel::send_queued_now`]）。
    queued_prompts: Vec<String>,
    /// このセッションのエージェントが実行中のターンへの差し込み（`_session/steering`）を広告している
    /// （`AgentEvent::SessionStarted.steerable`・ARCHITECTURE §7.6）。
    steerable: bool,
    /// 応答を待っている差し込み（送信待ちから「今すぐ差し込む」で送った 1 行）。1 本ずつ。ある間は
    /// 送信待ちを流さない（受け取られなかったら先頭へ戻して順番を守る）。
    steering: Option<PendingSteer>,
    /// エージェント側のセッション id（`SessionStarted` で控え、DB にも書く）。次にこのスレッドの
    /// エージェントを立ち上げ直すとき `session/load` に渡して会話を引き継ぐ（2026-09-08）。
    acp_session_id: Option<String>,
    /// transport が閉じた/セッションが終わったあと、まだ立て直していない。composer 直上に
    /// 「切れました」バナー + 再開ボタンを出す。次の送信か再開ボタンで消える。
    session_lost: bool,
    /// 再開中/再開直後の一言（引き継げた・引き継げなかった）。次のターン開始で消す。
    session_note: Option<SharedString>,
    /// いま握っているセッションの通し番号。古いセッションのポンプ終了（`session_ended`）を
    /// 立て直した新セッションへ誤配送しないための照合キー。
    session_serial: u64,
    /// 今のセッションへ **1 度でも prompt を送ったか**。先張りしただけで一度も使っていない
    /// セッションは、上限を超えたら畳んでよい（[`AgentPanel::retire_idle_prewarms`]）。
    session_used: bool,
    /// エージェントが起動してすぐ終わった時の終わり方と stderr の末尾（[`acp_client::AgentExited`]）。
    /// composer の上にカードで出す。**画面だけ・永続化しない**（stderr には秘密が混ざり得る）。次に
    /// セッションが開いた時と「閉じる」で消える。
    startup_exit: Option<acp_client::AgentExited>,
    /// 認証切れ（再ログインで直る失敗）で止まっている。composer 上部に「再ログインが必要」カードを
    /// 出す。**セッション（`command_tx`）は保持する**: claude-agent-acp は認証切れのセッションを
    /// 「sign-out respawn」として覚えており、次の prompt で Claude セッションを `resume` 付きで
    /// 作り直す（会話の文脈が残る）。プロセスを捨てると文脈も捨てることになる。
    /// resume に失敗して「session has ended」が返ったら [`acp_client::is_session_ended`] で送信路を捨てる。
    /// 永続化しない（プロセスの状態であって会話ではない）。
    auth_required: bool,
    /// ACP でログインできる方式（[`acp_client::AgentEvent::AuthRequired`]）。空 = 案内だけのカード。
    auth_choices: Vec<acp_client::AuthChoice>,
    /// 進行中のログイン（方式の名前と、エージェントが出した URL）。メモリだけで保存しない。
    auth_login: Option<AuthLogin>,
    /// 前のログインが通らなかった理由。メモリだけで保存しない。
    auth_detail: Option<String>,
    /// ログインで断られた発話がある（通ったら送り直す）。先張りや復元のセッションが断られただけなら
    /// 立たない＝返事済みの古い発話を勝手に送り直さない。
    auth_resend: bool,
    /// Chat モードのスレッドだけが持つ状態（フォルダ・書き込み許可・ピン）。`docs/CHAT.md`。
    chat: Option<chat::ChatThreadState>,
    /// いまのセッションを畳んでも会話を引き継げるか（エージェントが `loadSession` を広告）。
    /// `false` のスレッドのエージェントは自動では止めない（文脈が失われる）。
    session_resumable: bool,
    /// エージェントが最後に働いた時刻（送信・ターン終了・ターンの外で自分から動いた時）。自動停止の
    /// 起点。
    last_active_at_ms: i64,
    /// ターンの外で続いている仕事（`AgentEvent::BackgroundWork` の最新の全量）。残っている間は
    /// エージェントを自動で止めない（`idle.rs`）。プロセスの状態なので保存しない。
    background: acp_client::background::BackgroundWork,
    /// ターンの外で自分から動いた走りの控え（終わりを知らせるかの判断・`background_work.rs`）。
    own_runs: background_work::OwnRuns,
    /// ターンのトークンとコストの数え方（O11）。ターンが終わるたびに台帳 `turn_usage` へ書く。
    usage: usage::CostMeter,
    /// 今のセッションの使用量の鍵（R08）。セッションを立てた時の宛先と設定（`agent_servers.<id>.env`）で
    /// 決め、そのセッションのレート制限の知らせはここへ重ねる。後で設定を変えても、動いている
    /// セッションは前の鍵のまま（アカウントの切り替えは次に立てるセッションから効く・O14）。
    /// セッションを 1 度も立てていなければ `None`。
    usage_key: Option<usage::UsageKey>,
    /// 今のセッションの広告の在庫の鍵（[`StockKey`]・issue #38 H3）。セッションを立てた時に決め、その
    /// セッションの広告（モデル・思考量・権限モード）はこの鍵へ控える。接続やログインを替えた後は、
    /// 前のセッションの広告（`configs` / `available_modes`）をピルに出さない。
    stock_key: Option<StockKey>,
    /// エージェント側の過去の会話を開いたばかりで、`session/load` の再生を待っている（O15）。
    /// 起動時に `replay_history` を頼み、再生を transcript に積んだら（`SessionStarted` で）下ろす。
    replay_pending: bool,
    /// 「新しいセッションで続ける」の前置き（O15）。次の通常の送信（slash コマンドを除く）の頭に
    /// 1 回だけ付けて、送れたら捨てる。保存しない（再起動したら付かない＝人が言い直せば足りる）。
    handoff_preamble: Option<String>,
    /// `/fork` で開く途中なら、その元と預かった送信。開いたら `None`。
    fork: Option<PendingFork>,
    /// 席の決まり（Fleet の Captain など・FLEET-V2 §5.8）。`Some` の間は道具と権限を necoder が決める。
    seat: Option<SeatPolicy>,
    /// いま握っているセッションを席の決まりで起こしたか。席の有無と食い違ったら次の送信で立て直す
    /// （会話は `session/load` で引き継ぐ）。
    session_seated: bool,
    /// 席のスレッドで走っている道具（id → 種類と題名）。見張りは完了時に編集系かを判定し、
    /// 題名の無い許可要求（codex-acp の MCP の承認）はここから題名を引く。
    seat_tools: HashMap<String, seat::SeatToolCall>,
}

impl Thread {
    fn drop_held_prompt(&mut self) -> bool {
        self.fork
            .as_mut()
            .and_then(|fork| fork.held.take())
            .is_some()
    }

    /// 応答を待っていた差し込みを送信待ちの先頭へ戻す。セッションが終わった・立て直した＝もう応答は
    /// 来ない（文は届いたか分からないが、失うよりは送り直す側に倒す）。
    fn requeue_pending_steer(&mut self) {
        if let Some(steer) = self.steering.take() {
            self.queued_prompts.insert(0, steer.prompt);
        }
    }

    /// `/compact` を送る先の会話があるか（生きたセッション、**または**次の送信で `session/load` が
    /// 引き継ぐ id）。無いのは一度も起こしていないスレッドだけ＝圧縮する文脈が無い。
    ///
    /// **いつでも押せる**のが要件（2026-09-24 本人）。実行中は composer の送信と同じくキューに積んで
    /// ターン完了後に送り、トークン数では判定しない（使用量を報告しないエージェントでも文脈は溜まる）。
    /// 生きたセッションだけを条件にしていた頃は、idle の弁（`idle.rs`・既定 15 分）が止めた直後と
    /// 再起動直後（送信路は初回送信まで無い）に消えていた。
    pub(crate) fn can_compact(&self) -> bool {
        self.command_tx.is_some() || self.acp_session_id.is_some()
    }

    /// 一度は保存した会話に、まだ DB へ書いていない続きがあるか。一度も保存していないスレッド（送る前に
    /// 知らせの行だけが載った白紙）は数えない＝送っていない会話を履歴に出さない。
    fn has_unsaved_entries(&self) -> bool {
        self.persisted_entries > 0 && self.entries.len() > self.persisted_entries
    }

    /// 返事（か、自分から動いた走り）の終わりを画面の状態へ写す。`seen` = 目の前で終わった。
    fn mark_finished(&mut self, end: TurnEnd, seen: bool) {
        // 見ていないスレッドは「未確認」を灯す（見るまで残す）。開いたままのタブでも、裏のプロジェクト・
        // 隠したパネル・別の窓なら見ていない。今見ているスレッドだけ即 Idle へ。
        if !seen {
            self.done = Some(end);
            self.done_at = Some(std::time::Instant::now());
        }
        // 遷移スナップショット（P1 素材②）: Done = 最後の発言の末尾 1〜2 文。
        // 本文の無いターン（ツールのみ等）は直前の digest を保つ。
        let tail = self.entries.iter().rev().find_map(|entry| match entry {
            Entry::Agent(text) => digest_tail(text),
            _ => None,
        });
        if tail.is_some() {
            self.digest = tail;
        }
    }

    /// 現在の状態（herdr の 5 状態マップ・#）。Blocked（承認待ち）は Working（実行中）より優先で、
    /// これまで `running: bool` に埋もれていた「待ち」を分離する。Done は未確認ラッチ。
    fn activity(&self) -> ThreadActivity {
        if self.pending_permission.is_some() || self.pending_elicitation.is_some() {
            ThreadActivity::Blocked
        } else if self.running {
            ThreadActivity::Working
        } else if let Some(reason) = self.done {
            ThreadActivity::Done {
                interrupted: reason == TurnEnd::Interrupted,
            }
        } else {
            ThreadActivity::Idle
        }
    }

    fn empty(name: impl Into<SharedString>, index: usize) -> Thread {
        Thread {
            id: new_thread_id(),
            name: name.into(),
            color: thread_color(index),
            running: false,
            done: None,
            done_at: None,
            persisted_unseen: None,
            turn_started_at: None,
            created_at_ms: now_unix_ms(),
            last_input_at_ms: None,
            last_prompt: None,
            // 空＝「まだ何も選んでいない」。エージェントが広告した current をそのまま採用する。
            // ここに necoder 独自の綴りを置くと、広告と突き合わせたとき必ず外れる。
            model: SharedString::default(),
            permission_mode: SharedString::default(),
            effort: SharedString::default(),
            agent: "Claude Code".into(),
            context: Vec::new(),
            draft: String::new(),
            entries: Vec::new(),
            tokens_used: 0,
            tokens_max: 200_000,
            tokens_shown: 0.0,
            command_tx: None,
            available_modes: Vec::new(),
            current_mode_id: SharedString::default(),
            configs: Vec::new(),
            options: BTreeMap::new(),
            options_in_flight: HashSet::new(),
            pending_permission: None,
            pending_elicitation: None,
            persisted_entries: 0,
            touched_files: Vec::new(),
            plan: Vec::new(),
            name_is_custom: false,
            commands: Vec::new(),
            goal: None,
            goal_actions: Vec::new(),
            digest: None,
            muted: false,
            tier2: None,
            queued_prompts: Vec::new(),
            steerable: false,
            steering: None,
            acp_session_id: None,
            session_lost: false,
            startup_exit: None,
            session_note: None,
            session_serial: 0,
            session_used: false,
            auth_required: false,
            auth_choices: Vec::new(),
            auth_login: None,
            auth_detail: None,
            auth_resend: false,
            chat: None,
            session_resumable: false,
            last_active_at_ms: 0,
            background: Default::default(),
            own_runs: Default::default(),
            usage: usage::CostMeter::default(),
            usage_key: None,
            stock_key: None,
            replay_pending: false,
            handoff_preamble: None,
            fork: None,
            seat: None,
            session_seated: false,
            seat_tools: HashMap::new(),
        }
    }

    /// Working 中のライブ素材（Tier 1 の無料版・P1）: 実行中ツールの説明 + plan の進行中項目。
    /// 保存しない（描画のたびに最新を合成＝「今なにをしているか」が常に生）。
    fn live_digest(&self) -> Option<SharedString> {
        let tool = self.entries.iter().rev().find_map(|entry| match entry {
            Entry::Step { tool, .. } => Some(flatten_digest_line(tool)),
            _ => None,
        });
        let step = self
            .plan
            .iter()
            .find(|item| item.status == PlanStatus::InProgress)
            .map(|item| item.content.clone());
        match (tool, step) {
            (Some(tool), Some(step)) => Some(SharedString::from(format!("{tool} · {step}"))),
            (Some(tool), None) => Some(tool),
            (None, Some(step)) => Some(SharedString::from(step)),
            (None, None) => None,
        }
    }

    /// plan の (完了数, 総数)。plan なし = (0, 0)。
    fn plan_progress(&self) -> (u32, u32) {
        let total = self.plan.len() as u32;
        let done = self
            .plan
            .iter()
            .filter(|item| item.status == PlanStatus::Completed)
            .count() as u32;
        (done, total)
    }
}

/// digest 用の 1 行化: 複数行のツールタイトル（長いシェルコマンド等）は先頭行だけ残して
/// 「…」を付け、1 行でも長すぎれば切り詰める。稼働中ライン・生成中行・編隊セル・窓上部
/// ビーコンは全部この digest を表示するので、ここで畳めば縦に伸びない。
fn flatten_digest_line(text: &str) -> SharedString {
    const MAX_CHARS: usize = 100;
    let trimmed = text.trim();
    let first_line = trimmed.lines().next().unwrap_or("").trim_end();
    let mut flat: String = first_line.chars().take(MAX_CHARS).collect();
    if flat.len() < trimmed.len() {
        flat.push_str(" …");
    }
    SharedString::from(flat)
}

/// 遷移スナップショットの末尾抽出（Tier 1・P1）: テキスト末尾の 1〜2 文を 1 行に畳む。
/// LLM を使わない決定論抽出 — 「最後に何と言って終わったか」をそのまま見せる。
pub fn digest_tail(text: &str) -> Option<SharedString> {
    const MAX_CHARS: usize = 140;
    let flat = text.trim();
    if flat.is_empty() {
        return None;
    }
    // 段落の最後を対象に（コードブロック等の途中で切らない・行単位が最小単位）。
    let last_block: &str = flat.rsplit("\n\n").next().unwrap_or(flat);
    // 文区切り（。．.!?！?）で末尾 2 文を拾う。区切りが無ければブロック全体。
    let mut sentences: Vec<&str> = Vec::new();
    let mut start = 0usize;
    for (index, character) in last_block.char_indices() {
        if matches!(character, '。' | '．' | '!' | '？' | '！' | '?')
            || (character == '.'
                && last_block[index + character.len_utf8()..]
                    .chars()
                    .next()
                    .is_none_or(char::is_whitespace))
        {
            let end = index + character.len_utf8();
            let sentence = last_block[start..end].trim();
            if !sentence.is_empty() {
                sentences.push(sentence);
            }
            start = end;
        }
    }
    let rest = last_block[start..].trim();
    if !rest.is_empty() {
        sentences.push(rest);
    }
    let tail_count = sentences.len().saturating_sub(2);
    let mut joined = sentences[tail_count..].join(" ");
    // 改行は 1 行表示に潰す（herd 行 / セルヘッダは単行）。
    joined = joined.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.is_empty() {
        return None;
    }
    if joined.chars().count() > MAX_CHARS {
        let tail: String = joined
            .chars()
            .skip(joined.chars().count() - MAX_CHARS)
            .collect();
        joined = format!("…{tail}");
    }
    Some(SharedString::from(joined))
}

/// エントリのコピー用プレーンテキスト（GPUI の素のテキストは選択ドラッグ不可のため、
/// hover の ⧉ でエントリ単位コピーを提供する・M13 UX。本文のドラッグ選択は残件）。
/// 添付チップに出す短い名前。相対パス（プロジェクトの中）はそのまま、絶対パスはファイル名だけ。
/// 貼り付けた画像（`chat-paste/`）は機械が付けた名前なので「貼り付けた画像」と呼ぶ。
fn context_chip_label(text: &str) -> SharedString {
    if Path::new(text)
        .parent()
        .is_some_and(|parent| parent.ends_with("chat-paste"))
    {
        return SharedString::from(i18n::t!("agent.pasted_image"));
    }
    if !looks_absolute(text) {
        return SharedString::from(text.to_string());
    }
    // 区切りは両方見る（Windows のパスを mac で描くことも、その逆もある）。
    text.rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .map(|name| SharedString::from(name.to_string()))
        .unwrap_or_else(|| SharedString::from(text.to_string()))
}

/// **実行中 OS の規則で判定しない**絶対パス判定（`paths` crate と同じ規律）。
///
/// `Path::is_absolute()` は走っている OS の流儀で判じるので、Windows では `/Users/…` が、
/// mac では `C:\…` が「相対パス」に見える。ここは受け取った文字列を**描く**ための判定なので、
/// どちらの流儀の絶対パスも絶対として扱う（Windows CI で実際に踏んだ・2026-09-19）。
fn looks_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with('/')
        || path.starts_with("\\\\")
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'/' || bytes[2] == b'\\'))
}

/// image ブロックで送る 1 枚の上限。これを超える画像はパスの添付として残す（エージェントが
/// 自分で読む）。Claude の上限は 5 MB 程度で、base64 にすると 4/3 倍に膨らむ。
const PROMPT_IMAGE_MAX_BYTES: u64 = 3_500_000;

/// 添付のうち画像として送れる物を読む。戻り値は (画像, 画像として送った添付)。
/// 相対パスは宛先プロジェクト基準。読めない物（リモートのパスなど）は黙って対象外＝`@path` に残る。
fn load_prompt_images(
    context: &[SharedString],
    base: Option<&Path>,
) -> (Vec<acp_client::PromptImage>, Vec<SharedString>) {
    use base64::Engine as _;
    let mut images = Vec::new();
    let mut sent = Vec::new();
    for entry in context {
        let path = Path::new(entry.as_ref());
        let Some(mime_type) = prompt_image_mime(path) else {
            continue;
        };
        let absolute = match base {
            Some(base) if path.is_relative() => base.join(path),
            _ => path.to_path_buf(),
        };
        let small_enough = std::fs::metadata(&absolute)
            .is_ok_and(|metadata| metadata.is_file() && metadata.len() <= PROMPT_IMAGE_MAX_BYTES);
        if !small_enough {
            continue;
        }
        if let Ok(bytes) = std::fs::read(&absolute) {
            images.push(acp_client::PromptImage {
                mime_type: mime_type.to_string(),
                data: base64::engine::general_purpose::STANDARD.encode(bytes),
            });
            sent.push(entry.clone());
        }
    }
    (images, sent)
}

fn prompt_image_mime(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_string_lossy().to_ascii_lowercase();
    match extension.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

/// 目標の行に出す操作（O17）: エージェントが受けるもののうち、今の状態に合うもの。
fn goal_actions_for(
    status: acp_client::GoalStatus,
    supported: &[acp_client::GoalAction],
) -> Vec<acp_client::GoalAction> {
    use acp_client::{GoalAction, GoalStatus};
    let fitting = match status {
        GoalStatus::Active | GoalStatus::Blocked => vec![GoalAction::Pause, GoalAction::Clear],
        GoalStatus::Paused | GoalStatus::Limited => vec![GoalAction::Resume, GoalAction::Clear],
        GoalStatus::Complete | GoalStatus::Other => vec![GoalAction::Clear],
    };
    fitting
        .into_iter()
        .filter(|action| supported.contains(action))
        .collect()
}

/// `id` の Step が transcript に居るか（サブエージェントの手順の親を探す・O17）。
fn has_step(entries: &[Entry], id: &str) -> bool {
    entries
        .iter()
        .rev()
        .any(|entry| matches!(entry, Entry::Step { id: Some(step), .. } if step.as_ref() == id))
}

/// `parent_index` の Step（`parent_id`）の直下に居るサブエージェントの手順の添字（届いた順）。
fn subagent_step_indices(entries: &[Entry], parent_index: usize, parent_id: &str) -> Vec<usize> {
    entries
        .iter()
        .enumerate()
        .skip(parent_index + 1)
        .filter(|(_, entry)| {
            matches!(entry, Entry::Step { parent: Some(parent), .. } if parent.as_ref() == parent_id)
        })
        .map(|(index, _)| index)
        .collect()
}

/// サブエージェントの手順 `entry` の親の添字を近い順に（入れ子なら親の親も）。普通の手順・
/// 親が見つからない時は空。最後の要素が transcript の行として描かれている Step。
fn subagent_ancestry(entries: &[Entry], entry: usize) -> Vec<usize> {
    let mut ancestors = Vec::new();
    let mut current = entry;
    while let Some(Entry::Step {
        parent: Some(parent),
        ..
    }) = entries.get(current)
    {
        let Some(parent_index) = entries[..current].iter().rposition(
            |candidate| matches!(candidate, Entry::Step { id: Some(id), .. } if id == parent),
        ) else {
            break;
        };
        ancestors.push(parent_index);
        current = parent_index;
    }
    ancestors
}

/// `ToolCallInfo`（開始）から Step エントリを組む。args=主なパス / result=出力 / diffs=差分。
fn build_step_entry(info: ToolCallInfo) -> Entry {
    let mut tool = info.title.unwrap_or_default();
    let mut args = info.locations.first().cloned().unwrap_or_default();
    if let Some(compact) = compact_shell_heredoc(&tool) {
        tool = compact.label();
        args = compact.into_content();
    }
    let capped = info.output.map(|output| cap_output(&output));
    let result_lines = capped.as_ref().map(|(_, lines)| *lines).unwrap_or(0);
    Entry::Step {
        id: (!info.id.is_empty()).then(|| SharedString::from(info.id)),
        tool: SharedString::from(tool),
        args: SharedString::from(args),
        result: capped.map(|(text, _)| SharedString::from(text)),
        result_lines,
        diffs: info.diffs,
        parent: info.parent.map(SharedString::from),
    }
}

/// heredoc 付きコマンドを「見出し 1 行 + 展開領域の本文」へ畳んだ結果。
#[derive(Debug, PartialEq, Eq)]
enum CompactHeredoc {
    /// `cat > path <<'EOF'` — ファイル書き込みとして見せる（本文 = 書いた中身）。
    Write {
        path: String,
        append: bool,
        content: String,
    },
    /// それ以外（`python3 - <<'PY'` など）— 走ったコマンドを見出しに、本文 = 流し込んだ script。
    Script { command: String, content: String },
}

impl CompactHeredoc {
    /// Step の見出しに出す行。
    fn label(&self) -> String {
        match self {
            Self::Write { path, append, .. } => {
                let key = if *append {
                    "agent.file_append"
                } else {
                    "agent.file_write"
                };
                i18n::t!(key, "path" => path.as_str())
            }
            Self::Script { command, .. } => command.clone(),
        }
    }

    /// Step の展開領域へ回す heredoc 本文。
    fn into_content(self) -> String {
        match self {
            Self::Write { content, .. } | Self::Script { content, .. } => content,
        }
    }
}

/// Claude Code が Bash tool の title に載せる heredoc 付きコマンドを、見出し 1 行へ畳む。
///
/// `cd …; cat > path <<'EOF'\n<file 全文>\nEOF` はファイル書き込みとして、
/// `python3 - <<'PY'\n<script>\nPY` のような**標準入力へ流し込む実行**は走ったコマンドとして見せる。
/// どちらも**実行内容の可視性は失わない** — 畳むのは heredoc の本文だけで、それは Step の展開領域
/// （`▸` で開く）へ移る。畳まないと script 全文が transcript の見出しを占領する（2026-09-11 報告）。
fn compact_shell_heredoc(title: &str) -> Option<CompactHeredoc> {
    let command = title.trim();
    let command = command
        .strip_prefix("Bash(")
        .and_then(|inner| inner.strip_suffix(')'))
        .unwrap_or(command);
    let mut lines = command.lines();
    let first_line = lines.next()?.trim();
    let heredoc_at = first_line.rfind("<<")?;
    let marker = first_line[heredoc_at + 2..]
        .trim()
        .split_whitespace()
        .next()?
        .trim_matches(['\'', '"']);
    if marker.is_empty() {
        return None;
    }
    let command_before_heredoc = first_line[..heredoc_at].trim_end();
    if command_before_heredoc.is_empty() {
        return None;
    }

    // 本文は最初に marker だけの行が来るまで（shell の heredoc と同じ終端規則）。
    // 終端が無ければ heredoc として解釈しない＝畳まない。
    let rest: Vec<&str> = lines.collect();
    let end = rest.iter().position(|line| line.trim() == marker)?;
    let content = rest[..end].join("\n");
    let trailing = rest[end + 1..].join("\n");
    let trailing = trailing.trim_end();

    // 後続コマンドの無い `cat > path` だけをファイル書き込みとして見せる。後続があると
    // 見出しの「書き込み path」が実行内容を取りこぼすので、コマンドを見せる側へ倒す。
    if trailing.is_empty() {
        if let Some((path, append)) = heredoc_write_target(command_before_heredoc) {
            return Some(CompactHeredoc::Write {
                path,
                append,
                content,
            });
        }
    }
    let label = if trailing.is_empty() {
        command_before_heredoc.to_string()
    } else {
        format!("{command_before_heredoc}\n{trailing}")
    };
    Some(CompactHeredoc::Script {
        command: label,
        content,
    })
}

/// heredoc の手前が `cat > path` / `cat >> path`（`cd …;` 前置きも可）なら、その宛先と追記か。
fn heredoc_write_target(command_before_heredoc: &str) -> Option<(String, bool)> {
    let cat_command = command_before_heredoc
        .rsplit(';')
        .next()
        .unwrap_or(command_before_heredoc)
        .trim();
    if !cat_command.starts_with("cat ") {
        return None;
    }
    let redirect_at = cat_command.rfind('>')?;
    let append = redirect_at > 0 && cat_command.as_bytes()[redirect_at - 1] == b'>';
    let target = cat_command[redirect_at + 1..]
        .trim()
        .trim_matches(['\'', '"']);
    if target.is_empty() {
        return None;
    }
    Some((target.to_string(), append))
}

/// ACP tool の location/path から、言語指定のない出力に使う言語を推測する。
/// `src/lib.rs:42:7` のような行列付き location と、引用符付き引数の両方を扱う。
fn infer_language_from_tool_argument(value: &str) -> Option<lang::LanguageId> {
    fn candidate(value: &str) -> Option<lang::LanguageId> {
        let mut value = value.trim_matches(|character: char| {
            character.is_whitespace()
                || matches!(
                    character,
                    '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '{' | '}' | ','
                )
        });
        while let Some((path, suffix)) = value.rsplit_once(':') {
            if !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit()) {
                value = path;
            } else {
                break;
            }
        }
        lang::language_for_path(Path::new(value))
    }

    candidate(value).or_else(|| value.split_whitespace().find_map(candidate))
}

/// ツール出力を transcript 用に丸める（末尾を優先し 24 行まで。溢れは先頭で省略表示）。
/// この行数（または [`STEP_COLLAPSE_MIN_BYTES`] バイト）を超えるツール結果は既定で折り畳む。
/// 短い出力（コマンドの成否・数行）は畳む価値がないのでそのまま見せる。
const STEP_COLLAPSE_MIN_LINES: usize = 6;
const STEP_COLLAPSE_MIN_BYTES: usize = 400;

/// **ユーザー入力（User エントリ）を既定で折り畳む閾値**。貼り付けたログや長い仕様を送ると
/// transcript が自分の入力だけで埋まり、その後のエージェントの応答が画面の外へ押し出される
/// （ユーザー報告 2026-09-09）。行数と bytes の両方で見るのは、改行の無い長文の貼り付け
/// （折り返しで何十行にもなる）も同じように畳むため。
const USER_COLLAPSE_MIN_LINES: usize = 12;
const USER_COLLAPSE_MIN_BYTES: usize = 1000;
/// 折り畳んだときに見せる先頭の行数。「何を送ったか」が分かる程度は残す（全消しにしない）。
const USER_PREVIEW_LINES: usize = 8;
/// 折り畳んだときに見せる先頭の文字数（1 行の長文貼り付け用の上限）。
const USER_PREVIEW_CHARS: usize = 400;

/// transcript エントリの hover 操作ボタン（折り畳み・コピー）の一辺 px。
/// 本文に重ねて出すので枠 1px で押せる範囲を示す。22px では「狙って押せない・小さい」の
/// 指摘が続いたため 28px（2026-09-09）。
const ENTRY_CONTROL_SIZE: f32 = 28.;

/// transcript 上部に固定する「いまの問い」の帯を、展開したときの最大高（px）。
/// 帯が伸びて回答を画面外へ押し出すのが元の不具合なので、展開しても上限は外さない
/// （あふれは帯の中でスクロールする）。
const PINNED_PROMPT_MAX_HEIGHT: f32 = 160.;

/// 固定帯に出す本文と、▸（展開/折り畳み）を出すかを決める。
///
/// **畳んだ側は必ず 1 行**。ここが帯の高さの保証で、改行を含む問いでも帯が行数ぶん伸びない
/// （`truncate()` は横あふれしか畳まない）。畳んで中身が減らない短い問いには操作を生やさない。
fn pinned_prompt_body(prompt: &str, expanded: bool) -> (SharedString, bool) {
    let folded = flatten_digest_line(prompt);
    let foldable = folded.as_ref() != prompt.trim();
    if foldable && expanded {
        return (SharedString::from(prompt.trim().to_string()), true);
    }
    (folded, foldable)
}

/// この User エントリは畳む価値があるか（= 長い入力か）。
fn user_entry_foldable(text: &str) -> bool {
    text.lines().count() > USER_COLLAPSE_MIN_LINES || text.len() > USER_COLLAPSE_MIN_BYTES
}

/// 折り畳み時に見せる先頭部分。行でも文字数でも切る（改行の無い長文でも縮む）。
/// 末尾に `…` を付けて「続きがある」ことを示す。
fn user_entry_preview(text: &str) -> SharedString {
    let head: String = text
        .lines()
        .take(USER_PREVIEW_LINES)
        .collect::<Vec<_>>()
        .join("\n");
    let clipped: String = head.chars().take(USER_PREVIEW_CHARS).collect();
    let truncated = clipped.len() < text.len();
    if truncated {
        SharedString::from(format!("{}…", clipped.trim_end()))
    } else {
        SharedString::from(clipped)
    }
}

/// AI 応答本文の fenced コードブロックを折り畳む閾値。これを超える行数のコードは既定で
/// 先頭 [`CODE_COLLAPSE_HEAD_LINES`] 行だけ見せ、残りはトグルで開く（入力欄直上の最新出力が
/// 長いコードで画面を専有するのを防ぐ）。短いコードは畳む価値がないのでそのまま出す。
const CODE_COLLAPSE_MIN_LINES: usize = 12;
const CODE_COLLAPSE_HEAD_LINES: usize = 8;

/// ステップ見出しでツール名とパスを 1 行に並べる上限（これを超えるとパスは次行へ）。
/// `Read README.md` + パスのような短い名前だけを同じ行に置き、長いタイトルは折返しに専念させる。
const STEP_TITLE_INLINE_MAX_CHARS: usize = 48;

/// この文字数を超える（または改行を含む）ツール引数（Bash のコマンド等）は既定で 1 行に畳み、
/// ▸ クリックで全文展開する（結果 ⎿・Thinking・コードと同じ流儀）。短いパス・短いコマンドは
/// 畳む価値がないのでそのまま見せる。
const STEP_ARGS_COLLAPSE_MIN_CHARS: usize = 80;

/// 折り畳んだツール引数（⏺ の引数行）のヘッダ要約。1 行目だけを見せ、続きがあれば ⋯ を付ける
/// （複数行コマンドが transcript を専有しないように・横のあふれは overflow_hidden で切る）。
fn step_args_preview(tool: &str, args: &str) -> SharedString {
    if args.contains('\n') && infer_language_from_tool_argument(tool).is_some() {
        return SharedString::from(i18n::t!(
            "agent.result_lines",
            "n" => args.lines().count().max(1)
        ));
    }
    let first_line = args.lines().next().unwrap_or("").trim_end();
    let has_more = args.trim_end() != first_line;
    if has_more {
        SharedString::from(format!("{first_line} ⋯"))
    } else {
        SharedString::from(first_line.to_string())
    }
}

/// 折り畳んだツール結果（⎿）のヘッダ要約。複数行は「N 行」、1 行なら中身を短く切って見せる。
fn step_result_summary(result: &str, line_count: usize) -> SharedString {
    if line_count > 1 {
        SharedString::from(i18n::t!("agent.result_lines", "n" => line_count))
    } else {
        let line = result.trim();
        if line.chars().count() > 72 {
            let head: String = line.chars().take(72).collect();
            SharedString::from(format!("{head}…"))
        } else {
            SharedString::from(line.to_string())
        }
    }
}

/// transcript に載せるツール出力の**先頭**と**末尾**の保持行数。
///
/// 以前は「末尾 24 行だけ」だった。畳んだ要約は `⎿ ▸ N 行` と出るのに、その N は
/// **丸めた後**の行数で、開いても丸めた 24 行しか出てこなかった（＝畳みが嘘をついていた）。
/// 先頭も残すのは、`Read` の結果は頭が、`cargo build` の結果は尻が知りたいから。
/// どちらを残すかツールごとに決めるより、両端を残す方が単純で外さない。
const OUTPUT_HEAD_LINES: usize = 100;
const OUTPUT_TAIL_LINES: usize = 100;

/// ツール出力を transcript 用に丸める。戻り値は `(載せる本文, 丸める前の行数)`。
///
/// 行数を別に返すのは、畳んだ要約に**元の大きさ**を出すため。全文を持たない以上
/// 「開けば全部見える」とは言えないが、少なくとも「どれだけ大きいか」は正直に出す。
fn cap_output(text: &str) -> (String, usize) {
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len().max(1);
    if lines.len() <= OUTPUT_HEAD_LINES + OUTPUT_TAIL_LINES + 1 {
        return (text.trim_end().to_string(), total);
    }
    let hidden = lines.len() - OUTPUT_HEAD_LINES - OUTPUT_TAIL_LINES;
    let head = lines[..OUTPUT_HEAD_LINES].join("\n");
    let tail = lines[lines.len() - OUTPUT_TAIL_LINES..].join("\n");
    (
        format!(
            "{head}\n{}\n{tail}",
            i18n::t!("agent.output_truncated", "n" => hidden)
        ),
        total,
    )
}

fn entry_plain_text(entry: &Entry) -> String {
    match entry {
        Entry::User(text) | Entry::Thinking(text) | Entry::Agent(text) | Entry::Notice(text) => {
            text.to_string()
        }
        Entry::AutoPrompt(auto) => auto.text.to_string(),
        Entry::Step {
            tool, args, result, ..
        } => match result {
            Some(result) => format!("{tool} {args}\n{result}"),
            None => format!("{tool} {args}"),
        },
        Entry::Checkpoint { label, .. } => format!("checkpoint — {label}"),
        Entry::Shell(run) => run.plain_text(),
    }
}

/// サブシーケンス一致（fuzzy・M12-7）。クエリの文字が順番に現れれば true。
fn fuzzy_matches(haystack: &str, query: &str) -> bool {
    let mut chars = haystack.chars();
    query.chars().all(|needle| chars.any(|c| c == needle))
}

/// ＋context と @メンションの候補（先頭 `limit` 件）。クエリの文字が順に現れるパスのうち、
/// 語をそのまま含む物を先に、同じ扱いの中では短いパス（浅い・名前に近い）を先に並べる。
fn file_candidates(files: &[SharedString], query: &str, limit: usize) -> Vec<SharedString> {
    let query = query.to_lowercase();
    let mut matches: Vec<(bool, usize, &SharedString)> = files
        .iter()
        .filter_map(|path| {
            let lower = path.to_lowercase();
            fuzzy_matches(&lower, &query).then(|| (!lower.contains(&query), path.len(), path))
        })
        .collect();
    matches.sort_by_key(|(scattered, length, _)| (*scattered, *length));
    matches
        .into_iter()
        .take(limit)
        .map(|(_, _, path)| path.clone())
        .collect()
}

/// composer の `@` メンション補完（`/` 補完と同じ作り・2026-09-30）。
#[derive(Default)]
struct MentionCompletion {
    /// 打ちかけの `@語`（`@` の byte 位置, 語）。変わった時だけ候補を引き直す（点滅の notify では
    /// 2000 件を舐め直さない）。
    word: Option<(usize, String)>,
    /// 候補（`context_files` と同じ一覧を [`file_candidates`] で絞った物）。
    candidates: Vec<SharedString>,
    selected: usize,
    /// Esc で閉じた `@` の位置。その `@` の語を打っている間は開き直さない。
    dismissed_at: Option<usize>,
}

impl MentionCompletion {
    /// 候補窓を出しているか（キーを先取りするか）。
    fn open(&self) -> bool {
        self.word
            .as_ref()
            .is_some_and(|(start, _)| self.dismissed_at != Some(*start))
            && !self.candidates.is_empty()
    }
}

/// `@` 補完に出す候補の最大件数。
const MENTION_POPUP_ROWS: usize = 8;

/// キャレットの直前が打ちかけの `@語` なら `(@ の byte 位置, 語)`。
///
/// - 語は空白を含まず、キャレットの直後は行末か空白（書き終えた語の途中へ戻っただけでは開かない）
/// - `@` の直前は行頭・空白・ASCII 以外（日本語の直後でも開く。確定時に空白を挟む）。
///   `a@b` のようなメールアドレスでは開かない
/// - 日本語入力のままの `＠ｆｌｅ` も読む（語は半角に寄せて返す）
fn mention_query_at(before: &str, after: &str) -> Option<(usize, String)> {
    if after.chars().next().is_some_and(|c| !c.is_whitespace()) {
        return None;
    }
    let (start, sign) = before
        .char_indices()
        .rev()
        .find(|(_, c)| matches!(c, '@' | '＠') || c.is_whitespace())?;
    if sign.is_whitespace() {
        return None;
    }
    let opens = before[..start]
        .chars()
        .next_back()
        .is_none_or(|c| c.is_whitespace() || !c.is_ascii());
    let word = before[start + sign.len_utf8()..]
        .chars()
        .map(half_width)
        .collect();
    opens.then_some((start, word))
}

/// 全角英数記号（U+FF01〜U+FF5E）を半角へ。日本語入力のまま打った `＠ｆｌｅ` をファイル名と突き合わせる。
fn half_width(c: char) -> char {
    match c {
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
        _ => c,
    }
}

/// 添付・@メンションを Claude Code が**ファイルとして読む**綴り。Claude Code が拾うのは `@"…"` か、
/// 空白までの `@…`（末尾は英数字で終わる所まで縮む）。空白を含むパスや英数字で終わらないパス
/// （`メモ`・`(3)`）は囲まないと手前で切れ、添付されない（2026-09-30 に同梱の claude で実測）。
/// `"` を含むパスは囲めないのでそのまま（エージェントが本文のパスを見て自分で読む）。
fn mention_token(path: &str) -> String {
    let cut_short = path.chars().any(char::is_whitespace)
        || !path
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
    if cut_short && !path.contains('"') {
        format!("@\"{path}\"")
    } else {
        format!("@{path}")
    }
}

/// 候補を確定したときに `@語` と置き換える文字列。Claude Code は `@` の直前が行頭・空白・`。、？！`
/// のときだけ参照として読むので、日本語の直後なら空白を 1 つ挟む。末尾にも空白を足して語を閉じる
/// （閉じないとキャレットが語の末尾に残り、候補がまた開く）。
fn mention_insertion(before: Option<char>, path: &str) -> String {
    let gap = before.is_some_and(|c| !c.is_whitespace() && !matches!(c, '。' | '、' | '？' | '！'));
    format!("{}{} ", if gap { " " } else { "" }, mention_token(path))
}

/// 候補の 1 行: ファイル名と、その置き場所（プロジェクト相対のフォルダ）。
fn split_file_label(path: &str) -> (SharedString, SharedString) {
    match path.rsplit_once('/') {
        Some((directory, name)) => (
            SharedString::from(name.to_string()),
            SharedString::from(directory.to_string()),
        ),
        None => (
            SharedString::from(path.to_string()),
            SharedString::default(),
        ),
    }
}

/// 既定のスレッド名（"スレッド1" / "Thread 1"）。表示言語に追従する。
fn default_thread_name(index: usize) -> String {
    i18n::t!("agent.default_thread_name", "n" => index + 1)
}

/// 既定のプレースホルダ名か（空 or 既定スレッド名）。AI 自動命名の対象判定（#6）。
/// seed 名（"rope設計" 等）や既に付いた名前は対象外＝上書きしない。
///
/// 判定を**同梱ロケール全部**で回すのは、表示言語を切り替えても以前作ったタブが
/// 「まだ名前を付けていない」と見なされ続けるようにするため（名前自体は保存済みのユーザーデータ
/// なので、既に開いているタブを翻訳し直すことはしない）。
fn is_placeholder_name(name: &str) -> bool {
    let name = name.trim();
    if name.is_empty() {
        return true;
    }
    // Chat の既定名（どの言語で作られたチャットでも、まだ名前が付いていない物として扱う）。
    if i18n::available_locales()
        .into_iter()
        .any(|locale| i18n::translate_in(locale, "chat.new_chat").as_deref() == Some(name))
    {
        return true;
    }
    i18n::available_locales().into_iter().any(|locale| {
        let Some(template) = i18n::translate_in(locale, "agent.default_thread_name") else {
            return false;
        };
        let Some(prefix) = template.split("%{n}").next().filter(|p| !p.is_empty()) else {
            return false;
        };
        name.strip_prefix(prefix)
            .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()))
    })
}

/// エージェントが付けた会話名（`AgentEvent::TitleChanged`）をタブに載せる形へ。空白・改行は 1 つの
/// 空白に畳み、長すぎれば末尾を `…` で切る。空なら `None`（名前として使わない）。
/// Claude は題名を生成できない時に最初の依頼文をそのまま（最大 256 文字）名前にして送ってくる。
fn agent_title_for_tab(title: &str) -> Option<SharedString> {
    const MAX_CHARS: usize = 80;
    let flat = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return None;
    }
    if flat.chars().count() <= MAX_CHARS {
        return Some(flat.into());
    }
    let mut cut: String = flat.chars().take(MAX_CHARS - 1).collect();
    cut.push('…');
    Some(cut.into())
}

/// エージェント自身の命名を待つ時間（O2）。Claude は最初のターンの終了後に小さなモデルで題名を
/// 作って送ってくる（数秒）。その間に necoder 自前の命名（`claude -p` 等）を走らせると、課金が
/// 二重になり名前も 2 回変わる。待っても来なければ自前で付ける。
const AGENT_TITLE_GRACE: std::time::Duration = std::time::Duration::from_secs(8);

/// prompt がエージェントの slash コマンドか（`/name` で始まり、name に `/` を含まない）。
/// `/Users/me/a.rs を見て` のようにパスで始まる依頼は slash ではない（添付・context を付けて送る）。
fn is_slash_command(prompt: &str) -> bool {
    let Some(rest) = prompt.strip_prefix('/') else {
        return false;
    };
    let name = rest.split_whitespace().next().unwrap_or("");
    !name.is_empty() && !name.contains('/')
}

const FORK_COMMAND: &str = "fork";

/// 1 行の `/fork [名前]` なら `Some(名前)`（名前は省略できる）。
fn fork_command(prompt: &str) -> Option<Option<&str>> {
    if prompt.contains('\n') {
        return None;
    }
    let rest = prompt.strip_prefix('/')?.strip_prefix(FORK_COMMAND)?;
    if rest.is_empty() {
        return Some(None);
    }
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let name = rest.trim();
    Some((!name.is_empty()).then_some(name))
}

/// composer の `/` 補完の局面（O2）。composer の本文が変わるたびに [`slash_input`] で読み直す。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum SlashInput {
    /// 補完の対象外（行頭が `/` でない・複数行・IME 変換中）。
    #[default]
    Inactive,
    /// コマンド名を打っている途中（`/` の後ろ・空白の前）。値は絞り込み語。
    Query(String),
    /// `/name ` まで打って引数がまだ空。値はコマンド名（引数のヒントを出す）。
    AwaitingArgs(String),
}

/// composer の `/` 補完の状態。候補そのものは描画のたびにスレッドの一覧から絞る（持たない）。
#[derive(Default)]
struct SlashCompletion {
    input: SlashInput,
    /// 選んでいる候補（絞り込み後の並びの添字）。絞り込み語が変わると先頭へ戻す。
    selected: usize,
    /// Esc で閉じた。行頭の `/` が消えるまで開き直さない。
    dismissed: bool,
}

/// 補完（`/` コマンド・`@` メンション）が開いている間に先取りするキー（composer の Editor
/// アクションから写す）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompletionKey {
    Up,
    Down,
    /// Enter / Tab: 選んでいる候補を入れる。
    Accept,
    /// Esc: 閉じる。
    Dismiss,
}

/// `/` 補完に出す候補の最大行数（超えた分は選択に合わせて窓をずらす）。
const SLASH_POPUP_ROWS: usize = 8;

/// composer の 1 行目から `/` 補完の局面を読む。`single_line` = 本文が 1 行だけ、
/// `composing` = IME 変換中（変換中は開かない＝Enter を奪わない）。
fn slash_input(first_line: &str, single_line: bool, composing: bool) -> SlashInput {
    if composing || !single_line {
        return SlashInput::Inactive;
    }
    let Some(rest) = first_line.strip_prefix('/') else {
        return SlashInput::Inactive;
    };
    match rest.find(char::is_whitespace) {
        None => SlashInput::Query(rest.to_string()),
        Some(end) => {
            let (name, args) = rest.split_at(end);
            if !name.is_empty() && args.trim().is_empty() {
                SlashInput::AwaitingArgs(name.to_string())
            } else {
                SlashInput::Inactive
            }
        }
    }
}

/// `/` 補完の候補を絞って並べる（`commands` の添字を返す）。名前へのあいまい一致
/// （`ui::fuzzy_score`＝⌘P と同じ採点）の高い順、同点はエージェントが広告した順。
fn slash_matches(commands: &[acp_client::SlashCommand], query: &str) -> Vec<usize> {
    let mut scored: Vec<(usize, i32)> = commands
        .iter()
        .enumerate()
        .filter_map(|(index, command)| {
            ui::fuzzy_score(query, &command.name).map(|score| (index, score))
        })
        .collect();
    // 安定ソート＝同点は元の並びのまま。
    scored.sort_by(|left, right| right.1.cmp(&left.1));
    scored.into_iter().map(|(index, _)| index).collect()
}

/// 候補を選んだ時に composer へ入れる文字列。引数を続けて打てるよう末尾に空白を付ける。
/// Codex の skill（`$name`）は本文中の `$name` で呼ぶので `/` を付けない。
fn slash_insertion(name: &str) -> String {
    if name.starts_with('$') {
        format!("{name} ")
    } else {
        format!("/{name} ")
    }
}

/// 現在時刻（unix ms）。スレッドの開始/最終入力時刻の記録に使う。
pub fn now_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// unix ms を「たった今 / N分前 / N時間前 / N日前」へ整形する（herd 行・編隊セル・履歴 Picker・M14）。
/// 相対表記なのはタイムゾーン変換の依存を増やさず「サクッと見る」に十分なため。0 以下は「—」。
pub fn relative_time_label(unix_ms: i64) -> SharedString {
    let elapsed_ms = now_unix_ms().saturating_sub(unix_ms);
    if unix_ms <= 0 {
        return SharedString::from("—");
    }
    let minutes = elapsed_ms / 60_000;
    let label = if minutes < 1 {
        i18n::t!("time.just_now")
    } else if minutes < 60 {
        i18n::t!("time.minutes_ago", "count" => minutes)
    } else if minutes < 60 * 24 {
        i18n::t!("time.hours_ago", "count" => minutes / 60)
    } else {
        i18n::t!("time.days_ago", "count" => minutes / (60 * 24))
    };
    SharedString::from(label)
}

/// スレッド id（unix ms + プロセス内連番）。
fn new_thread_id() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    format!(
        "{}-{}",
        now_unix_ms(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

/// 閉じた会話の全文は匿名の一時領域へ退避する。DB の turn はツール出力や差分を
/// 省略するため、⌘⇧T 用には Entry をそのまま保存する。書けなければメモリに残す。
/// TempPath はファイル記述子を保持せず、復元時・パネル破棄時に自動削除される。
struct ClosedThread {
    thread: Thread,
    transcript: Option<tempfile::TempPath>,
}

impl ClosedThread {
    fn new(thread: Thread) -> Self {
        let mut closed = Self {
            thread,
            transcript: None,
        };
        if let Err(error) = closed.spill_entries() {
            eprintln!("閉じた会話の退避に失敗（メモリで保持）: {error:#}");
        }
        closed
    }

    fn spill_entries(&mut self) -> anyhow::Result<()> {
        use std::io::Write;
        if self.thread.entries.is_empty() {
            return Ok(());
        }
        // `!` のコマンドが止まり切っていない（手元は止める印を立てて終わりを待つ）間は退避しない。
        // 終わりの結果は閉じたスレッドの本文へ届く（`finish_shell_run`）。
        if self
            .thread
            .entries
            .iter()
            .any(|entry| matches!(entry, Entry::Shell(run) if run.is_running()))
        {
            return Ok(());
        }
        // tempfile は排他的に作成し、Unix では本人だけが読める権限にする。
        let mut file = tempfile::NamedTempFile::new()?;
        {
            let mut writer = std::io::BufWriter::new(file.as_file_mut());
            serde_json::to_writer(&mut writer, &self.thread.entries)?;
            writer.flush()?;
        }
        self.transcript = Some(file.into_temp_path());
        self.thread.entries = Vec::new();
        self.thread.last_prompt = None;
        Ok(())
    }

    fn restore_entries(&mut self) -> anyhow::Result<()> {
        if let Some(path) = self.transcript.as_ref() {
            let file = std::fs::File::open(path)?;
            let entries: Vec<Entry> = serde_json::from_reader(std::io::BufReader::new(file))?;
            self.thread.last_prompt = last_prompt_from_entries(&entries);
            self.thread.entries = entries;
            self.transcript = None;
        }
        Ok(())
    }
}

/// エージェントパネル本体（右ドックまるごとを描く）。
pub struct AgentPanel {
    threads: Vec<Thread>,
    active: usize,
    // ⌘W で閉じたスレッド（⌘⇧T で復元。会話履歴ごと戻す。新しいものが末尾）。
    closed_threads: Vec<ClosedThread>,
    theme: Theme,
    /// 宛先（アクティブプロジェクトのコンテキスト）。workspace が [`Self::set_destination`] で更新する。
    dest_project: SharedString,
    dest_branch: Option<SharedString>,
    /// ACP エージェントの起動 cwd（アクティブプロジェクトのルート）。無ければ送信できない。
    dest_cwd: Option<PathBuf>,
    /// 宛先のレシピ（`.necoder/recipes/*.md`・O16）。`/` 補完に `necoder:<名前>` で出す。
    recipes: Vec<recipes::Recipe>,
    /// 最後にレシピを読みに行った時（`/` を打つたびに fs を読まない）。
    recipes_read_at: Option<std::time::Instant>,
    dest_host: Arc<dyn Host>,
    /// 宛先ホストの使用量の鍵の「場所」（手元は空・SSH 先は表示名・R08）。描画は Host を呼ばない規律
    /// なので、宛先が変わった時に控えておく。
    dest_host_label: SharedString,
    composer: Entity<EditorView>,
    /// 固定レイアウトのマスコット。フレーム時計と paint invalidation を親 transcript から分離する。
    mascot: Entity<MascotView>,
    /// 主点字スピナー。10fps時計と invalidation を親 AgentPanel から分離する。
    composer_spinner: Entity<BrailleSpinnerView>,
    transcript_spinner: Entity<BrailleSpinnerView>,
    /// 実行中の末尾本文で「今ここまで打った」文字数（タイプライタ演出）。Zed の Markdown.selection と
    /// 同じく、生成中の本文も通常の選択可能パス（`push_selectable`）で描き、この reveal で表示末尾だけ
    /// 伸ばす。別ビューを持たないので生成中も過去本文と同じ選択機構に載る（2026-08-26 一本化）。
    live_reveal: usize,
    /// 現在タイプ中のストリームの同一性（thread.id + entry index + kind）。変わったら reveal を仕切り直す。
    live_key: Option<SharedString>,
    /// タイプライタの 40ms 時計が稼働中か（多重起動防止）。追いついたら false に戻る。
    live_ticker: bool,
    /// 実行中の末尾本文が最後に描画された時刻。非表示になったら reveal を即完了させる（打ち切り）。
    live_rendered_at: Option<std::time::Instant>,
    /// スレッド名モーダルの (対象 index, 入力欄)。ダブルクリックで開く・IME 正しい EditorView::plain（#4）。
    renaming: Option<(usize, Entity<EditorView>)>,
    /// transcript のスクロール（M13 UX: ホイールで遡れる。ストリーミング中は底に居る時だけ追従）。
    transcript_list: ListState,
    /// 設定から反映した（送信メッセージ, AI の返答本文）の文字サイズ。
    transcript_font_sizes: (f32, f32),
    /// 設定 `agent_pinned_prompt` を反映した固定プロンプトの表示可否（変化時だけ再描画する）。
    pinned_prompt_enabled: bool,
    /// 直近にレイアウトされたビューポート先頭の項目 index（[`Self::transcript_top_item`]）。
    transcript_top_item_seen: Cell<usize>,
    /// transcript 専用フォーカス。出力をドラッグした後の ⌘A / ⌘C を composer の選択状態から
    /// 独立させる（出力は read-only なのでテキスト入力先にはしない）。
    transcript_focus: FocusHandle,
    /// スレッドタブ列の横スクロール（タブが増えても潰さず左右へ送れる。縦ホイールも横送りにマップ）。
    tabs_scroll: ScrollHandle,
    /// 選択ピルのメニューの選択肢の縦スクロール（開いた時に選択中の行を見せる）。
    selector_menu_scroll: ScrollHandle,
    /// スレッドの見せ方（Bar 横タブ / List 縦リスト。登録式・スイッチャで切替）。
    tabs_view: AgentTabsView,
    /// Fleet の作業ペインに埋め込まれている（＝自前のスレッドタブ行を描かない）。
    /// 列が 3 本並ぶ面では、work pane のタブ行と二重になって中身の高さを食うため、
    /// スレッドの切替は左の作業ツリーとペインのタブに任せる（UI-SPEC §6.1）。
    embedded: bool,
    prompt_context: std::collections::HashMap<String, String>,
    /// List ビューの縦スクロール（スレッドが多いときリスト内で送る）。
    thread_list_scroll: ScrollHandle,
    /// transcript の選択可能リージョン（render で clear→push・mouse イベントが読む）。
    transcript_regions: Rc<RefCell<Vec<SelectableRegion>>>,
    /// いま描いている transcript item と、その中で次に積むリージョンの連番（= [`RegionId`] 発番器）。
    /// `list` はエントリを描く順も回数も約束しないので、登録順ではなくこの id を同一性にする。
    transcript_region_cursor: Cell<RegionId>,
    /// transcript のドラッグ選択（None = 選択なし）。⌘C でコピー・Esc/外クリックで解除。
    transcript_selection: Option<TranscriptSelection>,
    /// ドラッグ選択中の最新ポインタ位置（ビュー外へ引っ張った時の自動スクロールが読む）。
    transcript_drag_position: Option<gpui::Point<gpui::Pixels>>,
    /// transcript のドラッグ自動スクロール tick が走っているか（二重 spawn 防止）。
    transcript_autoscroll_running: bool,
    /// ACP のコードフェンス／ファイル出力用 tree-sitter 結果。描画ごとの再パースを避ける。
    syntax_cache: Rc<RefCell<SyntaxHighlightCache>>,
    /// Agent 本文の CommonMark 解析結果。マスコットや時計の再描画で再解析しない。
    markdown_cache: Rc<RefCell<MarkdownBlockCache>>,
    /// 選択されていない本文の `StyledText`（shape/wrap 済み TextLayout を含む）。
    styled_text_cache: Rc<RefCell<StyledTextEntityCache>>,
    /// ブロック本文 → 解決済みリンク（描画毎の再走査を避ける）。
    link_cache: Rc<RefCell<TranscriptLinkCache>>,
    /// トークン → 解決先（`None` = リンクにしない）。宛先プロジェクトが変われば捨てる。
    link_resolutions: Rc<RefCell<HashMap<String, Option<PathBuf>>>>,
    /// いまポインタが乗っているリンク（カーソルを指差しに変えるためだけに持つ）。
    hovered_link: Option<(RegionId, Range<usize>)>,
    /// 押した時にリンクの上だった（up で選択が空のままなら開く＝ドラッグ選択と両立させる）。
    pressed_link: Option<(RegionId, Range<usize>)>,
    /// composer 下部の選択ピルのうち開いているメニュー（None = 閉）。
    open_menu: Option<Selector>,
    /// スレッドタブ（一覧の行）の右クリックメニュー（O15。None = 閉）。
    thread_menu: Option<history::ThreadMenu>,
    /// transcript のリンクの右クリックメニュー（None = 閉）。
    link_menu: Option<link_menu::LinkMenu>,
    /// Add context の候補（プロジェクトのファイル相対パス。workspace が渡す）と開閉。
    context_files: Vec<SharedString>,
    context_menu_open: bool,
    /// ＋context の fuzzy 絞り込みクエリ（M12-7・Picker 化）。
    context_query: String,
    context_focus: Option<FocusHandle>,
    /// 添付チップに出す名前の上書き（添付のパス → 名前）。Design Mode の要素の切り抜きに
    /// 「◎ button#start」のような名前を付ける。無ければ `context_chip_label` の名前。
    context_labels: HashMap<SharedString, SharedString>,
    /// Enter 送信の現在値（送信ヒント表示 + トグルの状態。composer にも反映する）。
    submit_on_enter: bool,
    /// トークン表示のカウントアップ補間タスクが稼働中か（多重起動防止。追いついたら false に戻す＝idle 0%）。
    /// ローカル永続化 DB（M12-1。workspace が起動後に渡す。None = 永続化なしで動く）。
    storage: Option<storage::Storage>,
    /// Fleet では thread/AgentRun を TaskSpace に帰属させる stable ID。表示名や rail 順と分離する。
    storage_scope: Option<String>,
    token_ticker: bool,
    /// 直近の成功でマスコットがバンザイ中か（数秒で false に戻る）。世代番号で古いタイマーを無効化する。
    celebrating: bool,
    celebrate_gen: u32,
    /// 最後に親パネルが View tree へ描画された時刻。非表示 TaskSpace の本文・1Hz時計を止める。
    /// いま「見た」扱いのスレッド id（画面の外へ出たら消える）。
    viewed_thread: Option<String>,
    /// 「見た」にするのを待っているスレッド id。
    view_pending: Option<String>,
    last_rendered_at: Option<std::time::Instant>,
    /// 経過秒・承認待ち段階だけを更新する1Hz時計。マスコット/本文の高頻度時計とは独立。
    second_ticker: bool,
    /// 折り畳んだ Thinking のうちユーザーが開いたもの（thread.id, entry index）。実行中の最終ブロックは常に展開。
    expanded_thoughts: std::collections::HashSet<(String, usize)>,
    /// 展開したツール結果（⎿）。既定は折り畳み＝長いコード読み込みで transcript が流れないように
    /// （`expanded_thoughts` と同じく `(thread.id, entry index)` を外部集合で保持し Entry は軽量に保つ）。
    expanded_steps: std::collections::HashSet<(String, usize)>,
    /// 展開した AI 応答内コードブロック（`(thread.id, entry index, block index)`）。既定は折り畳み。
    /// entry 内に複数コードが在り得るので block index まで鍵に含める。
    expanded_code: std::collections::HashSet<(String, usize, usize)>,
    /// 展開したツール引数（⏺ の引数行）。既定は折り畳み＝長い/複数行コマンドで transcript が
    /// 流れないように（`expanded_steps` と同じ `(thread.id, entry index)` 鍵）。
    expanded_args: std::collections::HashSet<(String, usize)>,
    /// 開いたサブエージェントの手順（親の Step・O17）。既定は畳む＝親の行に「N 手順・最新の手順」だけ。
    expanded_subagents: std::collections::HashSet<(String, usize)>,
    /// 展開したユーザー入力（長い User エントリ）。既定は折り畳み（[`user_entry_foldable`]）。
    /// 同じく `(thread.id, entry index)` 鍵で Entry 自体は軽量に保つ。
    expanded_inputs: std::collections::HashSet<(String, usize)>,
    /// この panel の window がアクティブか（render で更新・GPUI が activation 変化で再描画するので追従する）。
    /// 完了音は**非アクティブ時のみ**鳴らす（見ている画面に音は要らない・P2）。
    window_active: bool,
    /// composer 入力欄の高さ（px）。上縁ハンドルのドラッグで [MIN, MAX] に変える。
    composer_height: f32,
    /// composer 入力欄を上縁ドラッグでリサイズ中か（root の on_mouse_move が読む）。
    resizing_composer: bool,
    /// リサイズ開始時のマウス Y と高さ（ドラッグ量の基準）。
    composer_resize_start_y: f32,
    composer_resize_start_height: f32,
    /// 広告の在庫（[`AgentAdvertisement`]・鍵は [`StockKey`]）。セッションがまだ開いていないタブの
    /// ピルは、同じ鍵のこの在庫から選択肢と表示名を引く。
    catalog: HashMap<StockKey, AgentAdvertisement>,
    /// エージェント別の在庫のうち接続やログインで変わらない物（slash コマンド・会話名）。
    harness_stock: HashMap<SharedString, HarnessStock>,
    /// 最後に確かめたログインの指紋（使用量の鍵ごと）。描画でファイルを見ないための控え
    /// （セッションを立てる時・ピルのメニューを開く時・設定が変わった時に確かめ直す）。
    login_fingerprints: HashMap<usage::UsageKey, u64>,
    /// 「接続はリモートのエージェントには渡さない」を知らせ済みのエージェント（表示名）。
    remote_connection_noted: std::collections::HashSet<SharedString>,
    /// 先張りの世代。タブを続けて切り替えた時、最後の予約だけを生かす。
    prewarm_gen: u32,
    /// この宛先で先張りを試したスレッド id。失敗しても連打しない（1 スレッド 1 回）。
    prewarmed: std::collections::HashSet<String>,
    /// 入力を始めたので起こし直したスレッド（[`Self::wake_agent_for_typing`]）。止めるたびに外す。
    typing_woken: std::collections::HashSet<String>,
    /// 使っていないエージェントを止めに来る次の見回り（一発のタイマー・`idle.rs`）。
    idle_sweep: Option<gpui::Task<()>>,
    /// 先張りで立てたセッションを持つスレッド id（古い順）。[`MAX_IDLE_PREWARMED_SESSIONS`] を
    /// 超えたら、まだ使われていない古い物から畳む。
    prewarm_order: Vec<String>,
    /// このパネルで先張りしてよいか。Fleet の Task セルは **false** — 画面に N 枚並べただけで
    /// エージェントのプロセスが N 本立つのを避ける（あちらは送信で立てる）。
    prewarm_allowed: bool,
    /// このパネルを人が見ているか（Workspace が [`Self::set_on_screen`] で配る）。パネルは
    /// プロジェクトごとに 1 枚あるので、見ていないパネルまで先張りするとレールの数だけ立つ。
    prewarm_on_screen: bool,
    /// Chat モードのパネルか（`chat.rs`）。スレッドは全部チャットで、cwd はチャットごとのフォルダ。
    chat_mode: bool,
    /// チャットの一覧（開いていないチャットは DB の行だけ）。変化の節目で作り直す。
    chat_rows: Vec<chat::ChatRow>,
    /// 一覧の絞り込み語（タイトル + 本文の全文検索）。
    chat_search: String,
    /// いま見ているチャットの成果物（新しい順）。一覧と同じ節目で読み直す＝描画のたびに readdir しない。
    chat_artifacts: Vec<PathBuf>,
    /// transcript 内の検索（⌘F・`search.rs`）。`None` = 閉じている。
    transcript_search: Option<search::TranscriptSearch>,
    /// `▣ プレビュー` チップを出してよいか（パス → 実在）の控え。描画のたびに stat しない。
    preview_exists: RefCell<HashMap<String, bool>>,
    /// 自前の命名（[`Self::maybe_auto_name`]）を待っている/走らせているスレッド id。
    /// ターンが続けて終わっても同じスレッドに命名の子プロセスを重ねない。
    auto_naming: std::collections::HashSet<String>,
    /// composer の `/` 補完（O2）。composer の変化を observe して局面を読み直す。
    slash: SlashCompletion,
    /// composer の `@` メンション補完。`/` 補完と同じく composer の変化で読み直す。
    mention: MentionCompletion,
    /// composer の本文が `!` のコマンド（シェルモード・#37）。立っている間 composer の下にヒントを出す。
    /// `/` 補完と同じく composer の変化で読み直す。
    shell_input: bool,
    /// 終了する時に `!` のコマンドを止める購読（パネルと一緒に外れる）。
    _stop_shell_on_quit: gpui::Subscription,
}

impl gpui::EventEmitter<PanelEvent> for AgentPanel {}

impl AgentPanel {
    fn is_visibly_active(&self) -> bool {
        self.window_active
            && self
                .last_rendered_at
                .is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(1500))
    }

    /// ターンが正常に終わったことを音で知らせる。**このパネルが見えていないときだけ**鳴らす
    /// （見ている画面に音は要らない・裏の窓/他アプリ作業中の完了に気づくための音・P2）。
    ///
    /// 「見えている」の判定に [`Self::is_visibly_active`] を使うのが要点。`window_active` は
    /// render でしか更新されないので、**画面に出ていないパネル**（Fleet の追加エージェント・
    /// Task セル・隠したチャット面・非アクティブな project space）は値が古いまま＝「見ている」と
    /// 誤認して永久に黙る（2026-09-18 に「Codex だと完了音が出ない」として踏んだ）。描画の鮮度まで
    /// 見れば、描かれていないパネル＝見えていない、として正しく鳴る。
    /// ミュート中のスレッドは鳴らさない。
    fn ring_done(&self, thread_index: usize, cx: &App) {
        if self.wants_done_sound(thread_index) {
            let settings = settings::get(cx);
            sound::play(
                sound::Cue::Done,
                &settings.sound_done,
                settings.sound_volume,
            );
        }
    }

    /// 完了音を鳴らすべきか。[`Self::wants_waiting_sound`] と同じく判断だけを分けてある
    /// （テストで音を出さずに条件を確かめる）。
    fn wants_done_sound(&self, thread_index: usize) -> bool {
        let muted = self
            .threads
            .get(thread_index)
            .is_some_and(|thread| thread.muted);
        !self.is_visibly_active() && !muted
    }

    /// 入力待ち（承認・質問）で止まったことを音で知らせる。**見えていないときだけ**鳴らす＝
    /// 別ウィンドウにいるか、同じ窓でも別スレッドを見ているとき。見ている画面には合図は要らない。
    /// 完了音（パネルが見えているかだけを見る）より広いのは、Blocked は**こちらの手番**だから
    /// ＝裏のタブで止まったまま気づかないのが一番困る（`docs/BACKGROUND.md` の原点痛点）。
    /// ミュート中のスレッドは鳴らさない。auto-allow で素通りした要求はブロックしないので対象外。
    fn ring_waiting(&self, thread_index: usize, cx: &App) {
        if self.wants_waiting_sound(thread_index) {
            let settings = settings::get(cx);
            sound::play(
                sound::Cue::Waiting,
                &settings.sound_waiting,
                settings.sound_volume,
            );
        }
    }

    /// 入力待ちの音を鳴らすべきか。鳴らす判断だけを分けてある（テストで音を出さずに条件を確かめる）。
    fn wants_waiting_sound(&self, thread_index: usize) -> bool {
        let seen = self.is_visibly_active() && self.active == thread_index;
        let blocked = self.threads.get(thread_index).is_some_and(|thread| {
            !thread.muted
                && (thread.pending_permission.is_some() || thread.pending_elicitation.is_some())
        });
        !seen && blocked
    }

    pub fn new(theme: Theme, cx: &mut Context<Self>) -> Self {
        let panel_id = cx.entity_id();
        cx.on_release(move |panel, cx| {
            // `!` で走らせたコマンドを残さない（窓を閉じた・パネルが無くなった）。
            panel.stop_all_shell_runs();
            let registry = cx.default_global::<RunningRegistry>();
            registry.1.remove(&panel_id);
            registry.rebuild();
        })
        .detach();
        // 終了する時も `!` のコマンドを止める（子は自分のプロセスグループで動くので、necoder が
        // 終わっても残る）。止める印を立て、runner が SIGTERM を送るまで少しだけ待つ。
        // 購読はパネルが持つ（パネルが無くなれば外れる）。
        let stop_shell_on_quit = cx.on_app_quit(|panel, cx| {
            let waiting = panel.stop_all_shell_runs();
            let timer = waiting.then(|| {
                cx.background_executor()
                    .timer(shell::SHELL_STOP_ON_QUIT_WAIT)
            });
            async move {
                if let Some(timer) = timer {
                    timer.await;
                }
            }
        });
        // 設定は global（settings.json が真実）から取る。live-reload / CLI / MCP 変更に observe で追従。
        let submit_on_enter = settings::get(cx).submit_on_enter;
        let composer =
            cx.new(|cx| EditorView::plain(theme.clone(), thread_color(0), submit_on_enter, cx));
        let mascot = cx.new(|_cx| MascotView::new(64.0));
        let composer_spinner = cx.new(|_cx| BrailleSpinnerView::new(9.0, thread_color(0)));
        let transcript_spinner = cx.new(|_cx| BrailleSpinnerView::new(8.0, thread_color(0)));
        // composer の Enter 送信要求（IME 変換中は来ない）を受けて submit する。
        cx.subscribe(&composer, |panel, _composer, event, cx| match event {
            ComposerEvent::Submit => panel.submit(cx),
            // 折り返し行数が変わった（入力・パネル幅変更）→ auto-grow の高さを再計算する。
            ComposerEvent::ContentHeightChanged => cx.notify(),
        })
        .detach();
        // 本文・IME の状態が変わるたびに `/` 補完の局面を読み直す（O2）。打鍵・Backspace・貼り付け・
        // undo・タブ切替の下書き差し替えのどれでも composer は notify するので、ここ 1 箇所で拾える。
        // 点滅の notify でも呼ばれるが、局面が変わらなければ何もしない（再描画を増やさない）。
        cx.observe(&composer, |panel, _composer, cx| {
            panel.refresh_slash_state(cx)
        })
        .detach();
        // `@` を打ったらファイル候補を出す（`/` 補完と同じく、打鍵・IME・削除・クリックでのキャレット
        // 移動のどれでも composer は notify するので、ここで開閉を決める）。
        cx.observe(&composer, |panel, _composer, cx| {
            panel.refresh_mention_state(cx)
        })
        .detach();
        // Chat: 止めておいたエージェントを、打ち始めた時点で起こし直す（送る頃には揃っている）。
        cx.observe(&composer, |panel, _composer, cx| {
            panel.wake_agent_for_typing(cx)
        })
        .detach();
        // 画像の貼り付け（スクリーンショット）→ 添付にして、次の 1 通に image ブロックで添える。
        cx.subscribe(
            &composer,
            |panel, _composer, image: &editor_view::PastedImage, cx| {
                // 添付になったパスは貼り付けでは使わない（保存できなかった時の報告は中で出す）。
                panel.attach_pasted_image(image, cx);
            },
        )
        .detach();
        // 設定変更（UI トグル / 手編集 / CLI / MCP のどれでも）に追従して composer へ反映。
        cx.observe_global::<settings::SettingsGlobal>(|panel, cx| {
            let settings = settings::get(cx);
            let font_sizes = settings.agent_font_sizes();
            if panel.transcript_font_sizes != font_sizes {
                panel.transcript_font_sizes = font_sizes;
                // 文字の折り返しと各項目の高さを測り直す。会話本文と選択は保持する。
                *panel.styled_text_cache.borrow_mut() = StyledTextEntityCache::default();
                panel.transcript_regions.borrow_mut().clear();
                panel
                    .transcript_list
                    .remeasure_items(0..panel.transcript_list.item_count());
                cx.notify();
            }
            let submit_on_enter = settings.submit_on_enter;
            if submit_on_enter != panel.submit_on_enter {
                panel.submit_on_enter = submit_on_enter;
                panel.composer.update(cx, |composer, cx| {
                    composer.set_submit_on_enter(submit_on_enter, cx)
                });
                cx.notify();
            }
            if panel.pinned_prompt_enabled != settings.agent_pinned_prompt {
                panel.pinned_prompt_enabled = settings.agent_pinned_prompt;
                cx.notify();
            }
            // 接続・認証の環境を替えたら、まだ使っていない先張りを今の設定で張り直す（issue #38 H3）。
            panel.retire_stale_prewarms(cx);
            // エージェントをオンにした・入れた直後も、見ているタブを先に繋いでピルの一覧を出す。もう
            // 繋がっている・試行済みなら対象にならないので、関係ない設定の変更では何も起きない。
            panel.schedule_prewarm(cx);
        })
        .detach();
        // 開発用: NECODER_AGENT_START_PROBE=<エージェントの名前> で、いまのスレッドをそのエージェントにして
        // セッションだけを立てる（**プロンプトは送らない**・initialize → session/new まで）。足したエージェントの
        // 起動（binary の配備を含む）を offscreen で確かめる。最初のパネル 1 枚だけが拾う。
        #[cfg(debug_assertions)]
        {
            static START_PROBE_CLAIMED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if let Ok(agent) = std::env::var("NECODER_AGENT_START_PROBE") {
                if !agent.trim().is_empty()
                    && !START_PROBE_CLAIMED.swap(true, std::sync::atomic::Ordering::SeqCst)
                {
                    cx.spawn(async move |panel, cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(800))
                            .await;
                        let started = panel
                            .update(cx, |panel, cx| panel.debug_start_session(agent.trim(), cx));
                        if let Err(error) = started {
                            eprintln!("NECODER_AGENT_START_PROBE: パネルが無い: {error:#}");
                        }
                    })
                    .detach();
                }
            }
        }
        // 開発用: NECODER_AGENT_SELECT_PROBE=<エージェントの名前> で、下のエージェントのピルで選んだのと
        // 同じ道（`select_option`）でいまのスレッドのエージェントを替え、モデルのメニューを開いておく。
        // **送信はしない**。選んだ直後の先張りでモデルの一覧が埋まるかを offscreen の撮影で確かめる。
        #[cfg(debug_assertions)]
        {
            static SELECT_PROBE_CLAIMED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if let Ok(agent) = std::env::var("NECODER_AGENT_SELECT_PROBE") {
                if !agent.trim().is_empty()
                    && !SELECT_PROBE_CLAIMED.swap(true, std::sync::atomic::Ordering::SeqCst)
                {
                    cx.spawn(async move |panel, cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(800))
                            .await;
                        let selected = panel.update(cx, |panel, cx| {
                            let agent = SharedString::from(agent.trim().to_string());
                            panel.select_option(Selector::Agent, agent, cx);
                            panel.open_menu = Some(Selector::Model);
                            cx.notify();
                        });
                        if let Err(error) = selected {
                            eprintln!("NECODER_AGENT_SELECT_PROBE: パネルが無い: {error:#}");
                        }
                    })
                    .detach();
                }
            }
        }
        // 開発用: NECODER_ACP_PROBE があれば、少し待って空スレッドへ自動送信（実機ストリーミングの自己検証）。
        // **最初に生成されたパネル 1 枚だけ**が拾う（レールに複数スロットがあると全パネルで発火し、
        // claude セッションが並走してしまう — 2026-08-27 の LP 素材撮りで実際に 5 本走った）。
        static ACP_PROBE_CLAIMED: std::sync::atomic::AtomicBool =
            std::sync::atomic::AtomicBool::new(false);
        if let Ok(probe) = std::env::var("NECODER_ACP_PROBE") {
            if !probe.trim().is_empty()
                && !ACP_PROBE_CLAIMED.swap(true, std::sync::atomic::Ordering::SeqCst)
            {
                cx.spawn(async move |panel, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(500))
                        .await;
                    panel
                        .update(cx, |panel, cx| {
                            panel.switch_thread(1, cx); // 種の無い空スレッドへ（応答が先頭で見える）
                            panel.send_prompt_text(probe, cx);
                            // 開発用: NECODER_OPEN_MENU=model|effort|mode|agent でセレクタを開いて撮る
                            // （広告設定が届くと再描画され実選択肢が出る）。
                            if let Ok(which) = std::env::var("NECODER_OPEN_MENU") {
                                let selector = match which.trim() {
                                    "model" => Some(Selector::Model),
                                    "effort" => Some(Selector::Effort),
                                    "mode" => Some(Selector::Mode),
                                    "agent" => Some(Selector::Agent),
                                    _ => None,
                                };
                                if let Some(selector) = selector {
                                    panel.open_menu = Some(selector);
                                }
                            }
                        })
                        .ok();
                })
                .detach();
            }
        }
        // 開発用: NECODER_TRANSCRIPT_SEL_PROBE=1 で transcript 選択を注入（M13 の描画+コピー検証）。
        if std::env::var("NECODER_TRANSCRIPT_SEL_PROBE").is_ok_and(|value| value == "1") {
            cx.spawn(async move |panel, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(1200))
                    .await;
                panel
                    .update(cx, |panel, cx| {
                        panel.transcript_selection = Some(TranscriptSelection {
                            start: TranscriptPoint {
                                region: RegionId { item: 0, sub: 0 },
                                offset: 3,
                            },
                            end: TranscriptPoint {
                                region: RegionId { item: 4, sub: 0 },
                                offset: 9,
                            },
                            selecting: false,
                        });
                        cx.notify();
                    })
                    .ok();
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(800))
                    .await;
                panel
                    .update(cx, |panel, _cx| match panel.transcript_selected_text() {
                        Some(text) => eprintln!("TRANSCRIPT_SEL({} bytes):\n{text}", text.len()),
                        None => eprintln!("TRANSCRIPT_SEL: none"),
                    })
                    .ok();
            })
            .detach();
        }
        // 開発用: NECODER_COMPOSER_PROBE="<text>" で composer に下書きを流し込む（折り返し等の描画検証）。
        if let Ok(text) = std::env::var("NECODER_COMPOSER_PROBE") {
            if !text.is_empty() {
                composer.update(cx, |composer, cx| composer.set_plain_text(&text, cx));
            }
        }
        // 開発用: NECODER_PLAN_PROBE=1 で実行プランを直接注入（M12-9 常設チェックリストの描画検証。
        // 実 ACP を起動せずに ●/☒/☐ の 3 状態が出ることをオフスクリーンで確かめる）。
        if std::env::var("NECODER_PLAN_PROBE").is_ok_and(|value| value == "1") {
            cx.spawn(async move |panel, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(400))
                    .await;
                panel
                    .update(cx, |panel, cx| {
                        let active = panel.active;
                        let items = vec![
                            PlanItem {
                                content: "text crate の設計を調査".into(),
                                status: PlanStatus::Completed,
                            },
                            PlanItem {
                                content: "Buffer trait の切り方を決める".into(),
                                status: PlanStatus::InProgress,
                            },
                            PlanItem {
                                content: "rope 移行の見積もりを出す".into(),
                                status: PlanStatus::Pending,
                            },
                        ];
                        panel.on_event(active, AgentEvent::Plan(items), cx);
                    })
                    .ok();
            })
            .detach();
        }
        // 開発用: NECODER_GOAL_PROBE=1 で目標（`/goal`）を直接注入する（O2 の composer 上の 1 行の
        // 描画検証。実エージェント無しで offscreen に写す）。
        #[cfg(debug_assertions)]
        if std::env::var("NECODER_GOAL_PROBE").is_ok_and(|value| value == "1") {
            cx.spawn(async move |panel, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(400))
                    .await;
                if let Err(error) = panel.update(cx, |panel, cx| {
                    let active = panel.active;
                    let goal = acp_client::AgentGoal {
                        objective: "cargo test --workspace を全部緑にして、落ちたテストの原因を 1 つずつ直す"
                            .into(),
                        status: acp_client::GoalStatus::Active,
                    };
                    panel.on_event(active, AgentEvent::GoalChanged(Some(goal)), cx);
                }) {
                    eprintln!("NECODER_GOAL_PROBE: パネルが無い: {error:#}");
                }
            })
            .detach();
        }
        // 開発用: NECODER_QUEUE_PROBE=steer|steering|interrupt|injected で、生成中のスレッドに送信待ちを
        // 積んで撮る（UI-SPEC §6 の送信待ち・実エージェント無し）。`steering` は応答待ちの差し込み、
        // `injected` は差し込みが受け取られた後の transcript（実経路の `Steered` を通す）。
        #[cfg(debug_assertions)]
        if let Ok(mode) = std::env::var("NECODER_QUEUE_PROBE") {
            cx.spawn(async move |panel, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(400))
                    .await;
                if let Err(error) = panel.update(cx, |panel, cx| panel.seed_queue_probe(&mode, cx))
                {
                    eprintln!("NECODER_QUEUE_PROBE: パネルが無い: {error:#}");
                }
            })
            .detach();
        }
        // 通常起動は空スレッド 1 本から始める（デモ transcript を新プロジェクトごとに種付けしない）。
        // offscreen 検証プローブはモック内容・複数タブが前提なので、その時だけ M4 由来の種を使う。
        // 既定エージェント + 前回のモデル/思考量を適用して「そのまま開く」を実現。
        let mut threads = if demo_threads_requested() {
            seed_threads()
        } else {
            vec![Thread::empty(default_thread_name(0), 0)]
        };
        for thread in &mut threads {
            apply_thread_defaults(thread, cx);
        }
        // 開発用: Claude Code の `cat > file <<EOF` 巨大 title を、実経路と同じ変換で描画確認する。
        // `expanded` なら本文を開き、拡張子由来の syntax color も確認できる。
        let mut expanded_args = std::collections::HashSet::new();
        if let Ok(mode) = std::env::var("NECODER_HEREDOC_PROBE") {
            if let Some(thread) = threads.first_mut() {
                let command = r#"cd /tmp/project; cat > src/tinyvc/data/acoustic_dataset.py <<'PYEOF'
"""Stage B dataset: frame-aligned crops."""

from pathlib import Path

import numpy as np
import soundfile as sf
import torch
from torch.utils.data import DataLoader, Dataset

class AcousticDataset(Dataset):
    """Load aligned source and target audio."""
PYEOF"#;
                let entry_index = thread.entries.len();
                thread.entries.push(build_step_entry(ToolCallInfo {
                    id: "heredoc-probe".to_string(),
                    title: Some(command.to_string()),
                    kind: Some(acp_client::ToolCallKind::Execute),
                    locations: Vec::new(),
                    diffs: Vec::new(),
                    output: None,
                    completed: Some(true),
                    parent: None,
                }));
                if mode == "expanded" {
                    expanded_args.insert((thread.id.clone(), entry_index));
                }
            }
        }
        // 開発用: サブエージェントの手順（O17）を実経路と同じ組み立てで積み、親の下の畳みを撮る。
        // `NECODER_SUBAGENT_PROBE=collapsed|expanded`。
        let mut expanded_subagents = std::collections::HashSet::new();
        if let Ok(mode) = std::env::var("NECODER_SUBAGENT_PROBE") {
            if let Some(thread) = threads.first_mut() {
                let step = |id: &str, title: &str, output: Option<&str>, parent: Option<&str>| {
                    build_step_entry(ToolCallInfo {
                        id: id.to_string(),
                        title: Some(title.to_string()),
                        kind: None,
                        locations: Vec::new(),
                        diffs: Vec::new(),
                        output: output.map(str::to_string),
                        completed: Some(true),
                        parent: parent.map(str::to_string),
                    })
                };
                let parent_index = thread.entries.len();
                thread.entries.push(step(
                    "subagent-probe",
                    "Task バッファの実装を調べる",
                    Some("ropey の Rope と sum-tree の差を 3 点にまとめた"),
                    None,
                ));
                for (id, title) in [
                    ("subagent-probe-1", "Read crates/editor_core/src/buffer.rs"),
                    ("subagent-probe-2", "Grep \"impl Buffer\" crates/"),
                    ("subagent-probe-3", "Bash cargo test -p editor_core"),
                ] {
                    thread
                        .entries
                        .push(step(id, title, None, Some("subagent-probe")));
                }
                if mode == "expanded" {
                    expanded_subagents.insert((thread.id.clone(), parent_index));
                }
            }
        }
        // 開発用: NECODER_TABS_PROBE=<n> でタブを n 枚まで水増しし、横スクロール（溢れ挙動）を検証する。
        if let Ok(count) = std::env::var("NECODER_TABS_PROBE") {
            if let Ok(count) = count.trim().parse::<usize>() {
                while threads.len() < count {
                    let index = threads.len();
                    let mut thread = Thread::empty(default_thread_name(index), index);
                    apply_thread_defaults(&mut thread, cx);
                    threads.push(thread);
                }
            }
        }
        // 初期表示は末尾（最新）を見せる（スクロール化 M13 での回帰防止）。
        // 開発用: NECODER_SCROLL_TOP で先頭のまま（transcript 上部＝Thinking 等の目視撮影用）。
        let initial_item_count = threads.first().map_or(1, |thread| thread.entries.len());
        let transcript_list = ListState::new(initial_item_count, ListAlignment::Top, px(800.));
        transcript_list.set_follow_mode(FollowMode::Tail);
        if std::env::var_os("NECODER_SCROLL_TOP").is_none() {
            transcript_list.scroll_to_end();
        }
        let syntax_cache = Rc::new(RefCell::new(SyntaxHighlightCache::default()));
        let markdown_cache = Rc::new(RefCell::new(MarkdownBlockCache::default()));
        let styled_text_cache = Rc::new(RefCell::new(StyledTextEntityCache::default()));
        AgentPanel {
            threads,
            storage: None,
            storage_scope: None,
            closed_threads: Vec::new(),
            active: 0,
            theme,
            dest_project: "—".into(),
            dest_branch: None,
            dest_cwd: None,
            recipes: Vec::new(),
            recipes_read_at: None,
            dest_host: LocalHost::shared(),
            dest_host_label: SharedString::default(),
            composer,
            mascot,
            composer_spinner,
            transcript_spinner,
            live_reveal: 0,
            live_key: None,
            live_ticker: false,
            live_rendered_at: None,
            renaming: None,
            transcript_list,
            transcript_font_sizes: settings::get(cx).agent_font_sizes(),
            pinned_prompt_enabled: settings::get(cx).agent_pinned_prompt,
            transcript_top_item_seen: Cell::new(0),
            transcript_focus: cx.focus_handle(),
            tabs_scroll: ScrollHandle::new(),
            selector_menu_scroll: ScrollHandle::new(),
            tabs_view: initial_tabs_view(&settings::get(cx).agent_tabs_view),
            embedded: false,
            prompt_context: std::collections::HashMap::new(),
            thread_list_scroll: ScrollHandle::new(),
            transcript_regions: Rc::new(RefCell::new(Vec::new())),
            transcript_region_cursor: Cell::new(RegionId { item: 0, sub: 0 }),
            transcript_selection: None,
            transcript_drag_position: None,
            transcript_autoscroll_running: false,
            syntax_cache,
            markdown_cache,
            styled_text_cache,
            link_cache: Rc::new(RefCell::new(TranscriptLinkCache::default())),
            link_resolutions: Rc::new(RefCell::new(HashMap::new())),
            hovered_link: None,
            pressed_link: None,
            open_menu: None,
            thread_menu: None,
            link_menu: None,
            context_files: Vec::new(),
            context_menu_open: false,
            context_query: String::new(),
            context_focus: None,
            context_labels: HashMap::new(),
            submit_on_enter,
            token_ticker: false,
            celebrating: false,
            celebrate_gen: 0,
            viewed_thread: None,
            view_pending: None,
            last_rendered_at: None,
            second_ticker: false,
            expanded_thoughts: std::collections::HashSet::new(),
            expanded_steps: std::collections::HashSet::new(),
            expanded_code: std::collections::HashSet::new(),
            expanded_args,
            expanded_inputs: std::collections::HashSet::new(),
            expanded_subagents,
            window_active: true,
            composer_height: COMPOSER_INPUT_DEFAULT,
            resizing_composer: false,
            composer_resize_start_y: 0.0,
            composer_resize_start_height: 0.0,
            catalog: HashMap::new(),
            harness_stock: HashMap::new(),
            login_fingerprints: HashMap::new(),
            remote_connection_noted: std::collections::HashSet::new(),
            prewarm_gen: 0,
            prewarmed: std::collections::HashSet::new(),
            typing_woken: std::collections::HashSet::new(),
            idle_sweep: None,
            prewarm_order: Vec::new(),
            prewarm_allowed: true,
            prewarm_on_screen: true,
            chat_mode: false,
            chat_rows: Vec::new(),
            chat_search: String::new(),
            chat_artifacts: Vec::new(),
            transcript_search: None,
            preview_exists: RefCell::new(HashMap::new()),
            auto_naming: std::collections::HashSet::new(),
            slash: SlashCompletion::default(),
            mention: MentionCompletion::default(),
            shell_input: false,
            _stop_shell_on_quit: stop_shell_on_quit,
        }
    }

    /// 新しい TaskSpace 用。通常 View の初回デモ transcript を持ち込まず、実 AgentRun 1 本で始める。
    pub fn new_task(theme: Theme, cx: &mut Context<Self>) -> Self {
        // スレッド色は**パネル横断で巡回**（2026-07-24 色モデル: Task 色はリポジトリ継承になったため、
        // 各 Task の 1 本目が全部同じ色にならないようグローバルに回す）。
        static TASK_THREAD_COLOR_SEED: std::sync::atomic::AtomicUsize =
            std::sync::atomic::AtomicUsize::new(0);
        let seed = TASK_THREAD_COLOR_SEED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut panel = Self::new(theme, cx);
        // Task セルは Fleet に何枚も並ぶ。並べただけでプロセスが増えないよう先張りしない。
        panel.prewarm_allowed = false;
        let mut thread = Thread::empty("Task", seed);
        apply_thread_defaults(&mut thread, cx);
        panel.threads = vec![thread];
        panel.active = 0;
        panel
    }

    /// Enter 送信の有効/無効をトグルする。**設定 store（settings.json が真実）を更新するだけ**で、
    /// 実際の反映（composer 更新・再描画）は `observe_global` 経由で起きる（UI / CLI / MCP と同じ経路）。
    fn toggle_submit_on_enter(&mut self, cx: &mut Context<Self>) {
        let value = !self.submit_on_enter;
        let result =
            settings::set_user_value(cx, "submit_on_enter", serde_json::Value::Bool(value));
        self.report_settings_save(result, cx);
    }

    /// 設定の保存結果を見る。失敗は workspace にトーストを頼む（黙って捨てない）。
    fn report_settings_save(&mut self, result: anyhow::Result<()>, cx: &mut Context<Self>) {
        if let Err(error) = result {
            cx.emit(PanelEvent::SettingsSaveFailed {
                message: settings::save_failure_message(&error),
            });
        }
    }

    /// 宛先チップに出すプロジェクト名・ブランチ・cwd を設定する（プロジェクト切替時に workspace が呼ぶ）。
    /// 永続化 DB を受け取る（workspace が起動後に呼ぶ・M12-1）。
    /// 過去のスレッドがあれば mock の種を置き換えて復元する（transcript は直近 200 turn）。
    pub fn set_storage(&mut self, storage: storage::Storage, cx: &mut Context<Self>) {
        self.set_storage_inner(storage, None, None, cx);
    }

    /// TaskSpace ごとに AgentRun を復元する。`legacy_project` は旧版が表示名を保存していた DB の
    /// 一方向移行用で、次回 persist から stable `scope` へ更新される。
    pub fn set_storage_for_scope(
        &mut self,
        storage: storage::Storage,
        scope: String,
        legacy_project: &str,
        cx: &mut Context<Self>,
    ) {
        self.set_storage_inner(storage, Some(scope), Some(legacy_project), cx);
    }

    /// 同じ作業場所に追加する独立 ACP。既存パネルの会話は復元せず、新しい会話だけを保存する。
    /// scope は共通なので再起動後の履歴には全ペインの会話が残る。
    pub fn set_storage_for_new_pane(&mut self, storage: storage::Storage, scope: String) {
        self.storage = Some(storage);
        self.storage_scope = Some(scope);
        self.persist_thread(self.active);
    }

    fn set_storage_inner(
        &mut self,
        storage: storage::Storage,
        scope: Option<String>,
        legacy_project: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let restored = storage
            .load_threads()
            .unwrap_or_default()
            .into_iter()
            .filter(|row| {
                scope.as_ref().is_none_or(|scope| {
                    row.3 == *scope || legacy_project.is_some_and(|legacy| row.3 == legacy)
                })
            })
            .collect::<Vec<_>>();
        // 過去バージョンが新プロジェクトへ種付けしたデモスレッドの残骸を掃除する（2026-08-17）。
        // 対象は「seed 名そのまま + 会話 0 件」だけ＝一度でも送信した/改名したスレッドは消さない。
        let (seed_leftovers, restored): (Vec<_>, Vec<_>) = restored.into_iter().partition(|row| {
            matches!(row.1.as_str(), "rope設計" | "tab色分け" | "gpui起動")
                && storage
                    .load_recent_turns(&row.0, 1)
                    .is_ok_and(|turns| turns.is_empty())
        });
        for row in &seed_leftovers {
            if let Err(error) = storage.delete_thread(&row.0) {
                eprintln!("デモスレッドの掃除に失敗（次回起動で再試行）: {error:#}");
            }
        }
        if !restored.is_empty() {
            let mut threads = Vec::new();
            for (
                id,
                name,
                color_index,
                _project,
                _branch,
                agent,
                // 選択の正は sticky。これは sticky が空のときの**表示と初回起動の希望**に使う。
                last_used_model,
                tokens_used,
                tokens_limit,
                created_at_ms,
                last_input_at_ms,
            ) in restored
            {
                let mut thread = Thread::empty(name, color_index as usize);
                thread.id = id.clone();
                thread.created_at_ms = created_at_ms;
                thread.last_input_at_ms = last_input_at_ms;
                // 旧 DB 行（agent=NULL）は保存当時の Agent を知り得ないため現在の明示既定へ。
                // 新しい行は thread 固有の Agent を復元し、Claude Code へ勝手に戻さない。
                // 足したエージェント（H1）は今の設定の一覧で引く（名前を変えていても id で当たる）。
                let recorded_agent = agent
                    .and_then(|agent| settings::agent_by_label(cx, &agent))
                    .map(|agent| SharedString::from(agent.label().to_string()));
                thread.agent = recorded_agent
                    .clone()
                    .unwrap_or_else(|| default_agent_name(cx));
                // 復元スレッドも **その agent の sticky** で開く。DB の `threads.model` は
                // 「そのスレッドが何を使ったか」の記録であって、次に何を選ぶかの正ではない
                // （Zed も resume 時に既定 config を適用する）。ここで DB 値を採ると、
                // 古い行に残る旧語彙が sticky を打ち消して毎回エージェント既定へ落ちる。
                apply_agent_sticky(&mut thread, cx);
                // ただし sticky が**空**（＝一度もピルで選んでいない）なら、その行が最後に使った
                // モデルを採る。セッションは初回送信まで立たない＝広告も届かないので、ここで
                // 空のままだとピルが起動直後ずっと「—」になる（0.1.14 の実害）。sticky を
                // 上書きしないので「旧語彙が sticky を打ち消す」問題は起きず、広告に無い綴りなら
                // `AgentEvent::Configs` が広告 current へ落とす。agent を記録していない旧行は
                // 別 vendor の綴りを持ち込みかねないので対象外。
                if thread.model.is_empty() && recorded_agent.is_some() {
                    if let Some(model) = last_used_model.filter(|model| !model.is_empty()) {
                        thread.model = model.into();
                    }
                }
                thread.tokens_used = tokens_used.max(0) as u32;
                thread.tokens_shown = thread.tokens_used as f32;
                if tokens_limit > 0 {
                    thread.tokens_max = tokens_limit as u32;
                }
                let turns = storage
                    .load_recent_turns(&id, RESTORED_TURNS)
                    .unwrap_or_default();
                thread.entries = turns.into_iter().map(entry_from_turn).collect();
                thread.persisted_entries = thread.entries.len();
                threads.push(thread);
            }
            // 前回のエージェント側セッション id。立ち上げ直しで会話を引き継ぐ鍵（無ければ新規）。
            let sessions = storage.load_thread_sessions().unwrap_or_default();
            // 人が付けた名前の印（エージェントの会話名で上書きしない・O2）。
            let custom_names = storage.load_custom_named_threads().unwrap_or_default();
            let muted = muted_thread_ids(&storage);
            let unseen = unseen_thread_marks(&storage);
            for thread in &mut threads {
                if let Some((_, session_id)) = sessions.iter().find(|(id, _)| *id == thread.id) {
                    thread.acp_session_id = Some(session_id.clone());
                }
                thread.name_is_custom = custom_names.contains(&thread.id);
                thread.muted = muted.contains(&thread.id);
                restore_unseen_mark(thread, &unseen);
            }
            self.threads = threads;
            self.active = 0;
        } else {
            // 初回起動: 現在の（種）スレッドをメタだけ登録（mock 会話の本文は書かない）。
            for (index, thread) in self.threads.iter_mut().enumerate() {
                thread.persisted_entries = thread.entries.len();
                let _ = storage.upsert_thread(
                    &thread.id,
                    thread.name.as_ref(),
                    index as i64,
                    scope.as_deref().unwrap_or(""),
                    None,
                    Some(thread.agent.as_ref()),
                    Some(thread.model.as_ref()),
                    thread.tokens_used as i64,
                    thread.tokens_max as i64,
                );
            }
        }
        self.storage = Some(storage);
        self.storage_scope = scope;
        if std::env::var_os("NECODER_SCROLL_TOP").is_none() {
            self.reset_transcript_list(true); // 復元直後も末尾（最新）を見せる
        }
        // 起動直後にモデル/モードの一覧が要る＝ここで先に繋ぐ（0.1.14 の「ピルが — のまま」の根治）。
        self.schedule_prewarm(cx);
        cx.notify();
    }

    /// 未永続の entries を DB へ追記し、スレッドのメタを upsert する（ターンの終わり・送信・エージェントが
    /// 自分から動いた走りの終わり・止める時・M12-1）。書いた本文にはもう足せないので、書いている途中では
    /// 呼ばない。
    fn persist_thread(&mut self, thread_index: usize) {
        let Some(storage) = self.storage.clone() else {
            return;
        };
        let Some(thread) = self.threads.get_mut(thread_index) else {
            return;
        };
        for index in thread.persisted_entries..thread.entries.len() {
            let (role, content) = turn_from_entry(&thread.entries[index]);
            match storage.insert_turn(&thread.id, role, &content) {
                Ok(turn_id) => {
                    thread.persisted_entries = index + 1;
                    // 走っている途中で保存した `!` の行は、終わった時にこの行を書き換える。
                    if let Some(Entry::Shell(run)) = thread.entries.get_mut(index) {
                        run.note_stored(turn_id);
                    }
                }
                Err(error) => {
                    eprintln!("turn の永続化に失敗: {error:#}");
                    return; // ここから先は persisted_entries を進めない = 次回リトライ
                }
            }
        }
        self.persist_thread_meta(thread_index);
    }

    /// スレッドのメタ（名前・色・宛先・agent・モデル・トークン累計）だけを upsert する。本文は書かない
    /// （ターンの途中に呼んでも、生成中の途切れた本文を DB に残さない）。
    fn persist_thread_meta(&self, thread_index: usize) {
        let Some(storage) = self.storage.as_ref() else {
            return;
        };
        let project = self
            .storage_scope
            .clone()
            .unwrap_or_else(|| self.dest_project.to_string());
        let branch = self.dest_branch.clone();
        let Some(thread) = self.threads.get(thread_index) else {
            return;
        };
        // 色 index は巡回パレットの逆引き（見つからなければ 0）。
        let color = thread.color;
        let color_index = (0..12).find(|i| thread_color(*i) == color).unwrap_or(0) as i64;
        if let Err(error) = storage.upsert_thread(
            &thread.id,
            thread.name.as_ref(),
            color_index,
            &project,
            branch.as_ref().map(|branch| branch.as_ref()),
            Some(thread.agent.as_ref()),
            Some(thread.model.as_ref()),
            thread.tokens_used as i64,
            thread.tokens_max as i64,
        ) {
            eprintln!("スレッドの永続化に失敗: {error:#}");
        }
    }

    /// ターンの使用量（トークン・コスト）を台帳 `turn_usage` へ 1 行書く（O11・Stats の日別集計の元）。
    /// エージェントが何も報告しなかったターンは書かない。DB が無い（テスト・一部の検証起動）時は捨てる。
    fn record_turn_usage(&mut self, thread_index: usize, cx: &mut Context<Self>) {
        let Some(thread) = self.threads.get_mut(thread_index) else {
            return;
        };
        let Some(spend) = thread.usage.take_turn() else {
            return;
        };
        let Some(storage) = self.storage.as_ref() else {
            return;
        };
        let record = storage::TurnUsageRecord {
            thread_id: thread.id.clone(),
            agent: thread.agent.to_string(),
            ended_at: now_unix_ms(),
            // 報告の無いトークンは 0 と書かない（NULL のまま・R08）。
            tokens: spend.tokens.map(|tokens| storage::TurnTokenCounts {
                input: tokens.input,
                output: tokens.output,
                cached_read: tokens.cached_read,
                cached_write: tokens.cached_write,
                total: tokens.total,
            }),
            cost_usd: spend.cost_usd,
            session_cost_usd: spend.session_total_usd,
        };
        // 追記するだけなので UI スレッドで DB を待たない（R11・ターンの終わりの応答を止めない）。
        let storage = storage.clone();
        cx.background_executor()
            .spawn(async move {
                if let Err(error) = storage.record_turn_usage(&record) {
                    eprintln!("ターンの使用量を記録できない: {error:#}");
                }
            })
            .detach();
    }

    /// 最初のターン後、まだ既定名なら会話の冒頭から AI にタイトルを付けてもらう（#6・非同期）。
    /// 手動改名済み or 既に命名済み（＝プレースホルダでない）スレッドは対象外。失敗は静かに既定名のまま。
    ///
    /// **エージェントが自分で会話名を送ってくるなら任せる**（O2）: 一度でも `TitleChanged` を送って
    /// きた agent は即やめ、まだ分からない agent は [`AGENT_TITLE_GRACE`] だけ待ってから、その間に
    /// 名前が付かなかった時だけ自前の命名（子プロセス）を走らせる。
    fn maybe_auto_name(&mut self, thread_index: usize, cx: &mut Context<Self>) {
        if !settings::get(cx).agent_auto_name {
            return;
        }
        let Some(thread) = self.threads.get(thread_index) else {
            return;
        };
        if !self.needs_own_auto_name(thread) || self.auto_naming.contains(&thread.id) {
            return;
        }
        // 会話の冒頭（最初の user 発言 + 最初の agent 応答の先頭）を excerpt に。
        let Some(first_user) = thread.entries.iter().find_map(|entry| match entry {
            Entry::User(text) => Some(text.to_string()),
            _ => None,
        }) else {
            return; // まだ発話がない
        };
        let first_agent = thread.entries.iter().find_map(|entry| match entry {
            Entry::Agent(text) => Some(text.chars().take(400).collect::<String>()),
            _ => None,
        });
        let excerpt = match first_agent {
            Some(agent) => format!("User: {first_user}\n\nAgent: {agent}"),
            None => format!("User: {first_user}"),
        };
        let Some(cwd) = self.session_cwd(thread_index) else {
            return;
        };
        let host = self.dest_host.clone();
        // タイトル生成はユーザーの既定 Agent の vendor CLI で（Claude 決め打ちをやめる・#6）。
        // 既定 agent に一発生成 CLI が無ければタイトルは既定名のまま（壊さない）。
        let Some(oneshot) = default_oneshot_template(cx) else {
            return;
        };
        let thread_id = thread.id.clone();
        self.auto_naming.insert(thread_id.clone());
        cx.spawn(async move |panel, cx| {
            // エージェント自身の命名を少し待つ。その間に名前が付いた・人が改名した・この agent が
            // 名前を送ってくると分かった、のどれかなら自前の命名はしない（子プロセスを立てない）。
            cx.background_executor().timer(AGENT_TITLE_GRACE).await;
            let still_needed = panel
                .update(cx, |panel, _cx| {
                    let needed = panel
                        .thread_index_by_id(&thread_id)
                        .and_then(|index| panel.threads.get(index))
                        .is_some_and(|thread| panel.needs_own_auto_name(thread));
                    if !needed {
                        panel.auto_naming.remove(&thread_id);
                    }
                    needed
                })
                .unwrap_or(false);
            if !still_needed {
                return;
            }
            let generated = cx
                .background_executor()
                .spawn(
                    async move { project::name_thread_on(host.as_ref(), &cwd, &excerpt, oneshot) },
                )
                .await;
            panel
                .update(cx, |panel, cx| {
                    panel.auto_naming.remove(&thread_id);
                    let Ok(name) = generated else {
                        return; // claude 未導入等 → 既定名のまま（静かに諦める）
                    };
                    if let Some(index) = panel.thread_index_by_id(&thread_id) {
                        let thread = &mut panel.threads[index];
                        // 生成待ちの間にユーザーが手動改名していたら尊重する。
                        if !thread.name_is_custom && is_placeholder_name(&thread.name) {
                            let name = SharedString::from(name);
                            thread.name = name.clone();
                            cx.emit(PanelEvent::ThreadAutoNamed { name });
                            // メタだけ（生成が長引けば次のターンが走っている＝本文は書かない）。
                            panel.persist_thread_meta(index);
                            panel.refresh_chat_rows(cx);
                            cx.notify();
                        }
                    }
                })
                .ok();
        })
        .detach();
    }

    /// necoder 自前の命名（`claude -p` 等）が要るスレッドか: 人が名前を付けていない・まだ既定名・
    /// その agent が会話名を自分で送ってこない（O2）。
    fn needs_own_auto_name(&self, thread: &Thread) -> bool {
        let agent_names_itself = self
            .harness_stock
            .get(&thread.agent)
            .is_some_and(|stock| stock.sends_titles);
        !thread.name_is_custom && is_placeholder_name(&thread.name) && !agent_names_itself
    }

    /// このパスを触ったスレッドの色（色リンク・M12-4）。複数スレッドなら最後に触った方。
    pub fn touched_color_for(&self, path: &std::path::Path) -> Option<Hsla> {
        self.threads
            .iter()
            .rev()
            .find(|thread| thread.touched_files.iter().any(|touched| touched == path))
            .map(|thread| thread.color)
    }

    /// アクティブスレッドが触ったファイル一覧（「触ったファイル n」チップ用・M12-4）。
    pub fn active_touched_files(&self) -> Vec<std::path::PathBuf> {
        self.threads
            .get(self.active)
            .map(|thread| thread.touched_files.clone())
            .unwrap_or_default()
    }

    /// 宛先チップ（プロジェクト名・ブランチ・host・cwd）を差し替える。
    ///
    /// ＋context の候補ファイル一覧は**ここでは受け取らない**。一覧を作るには host へ
    /// `list_files` を投げる必要があり、remote では SSH の往復になる。宛先の表示だけ即座に
    /// 更新し、一覧は [`Self::set_context_files`] で後から届ける（2026-09-05 のハング対策）。
    pub fn set_destination(
        &mut self,
        project: SharedString,
        branch: Option<SharedString>,
        host: Arc<dyn Host>,
        cwd: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let destination_changed = self.dest_host.id() != host.id() || self.dest_cwd != cwd;
        self.dest_project = project;
        self.dest_branch = branch;
        self.dest_host_label = usage::host_label(host.as_ref());
        self.dest_host = host;
        self.dest_cwd = cwd;
        if destination_changed {
            // 別プロジェクトの候補を出したままにしない（新しい一覧が届くまでは空）。
            self.context_files.clear();
            // パスリンクの解決も別ルート基準になる。
            self.forget_link_resolutions();
            for thread in &mut self.threads {
                thread.command_tx = None;
                // slash コマンドはプロジェクトの設定（コマンド・skill・MCP）で変わる。前の宛先の
                // 一覧は捨て、新しいセッションの広告で埋め直す（在庫も同じ理由で捨てる）。
                thread.commands.clear();
            }
            for stock in self.harness_stock.values_mut() {
                stock.commands.clear();
            }
            // 宛先が変われば cwd も変わる＝別のセッション。先張りの試行履歴も畳んで張り直す。
            self.prewarmed.clear();
            self.prewarm_order.clear();
            self.schedule_prewarm(cx);
            // レシピも宛先ごと（O16）。
            self.recipes.clear();
            self.refresh_recipes(cx);
        }
        self.sync_running_registry(cx);
        cx.notify();
    }

    /// ＋context の候補ファイル一覧を差し替える（背景で列挙し終わった時点で呼ばれる）。
    pub fn set_context_files(&mut self, files: Vec<SharedString>, cx: &mut Context<Self>) {
        if self.context_files == files {
            return;
        }
        self.context_files = files;
        // 索引が届くまで解決できなかったトークンを引き直す（裸のファイル名はこの索引で効く）。
        self.forget_link_resolutions();
        // 一覧が届く前に打っていた `@語` の候補も引き直す。
        self.mention.word = None;
        self.refresh_mention_state(cx);
        cx.notify();
    }

    /// 実行中スレッド台帳（Global・全窓横断）へ自窓の状態を書く（⌘O ダッシュボード用・M12-12）。
    /// 各パネルの行を保持してから root ごとにまとめる。他の ACP の状態を上書きしない。
    ///
    /// 台帳を見ている側（Dock バッジ・スリープの抑止）は、変わった知らせを受けてからパネルを読みに来る。
    /// 宛先のフォルダを持たないパネル（Chat）は行を載せないが、変わったことは同じように知らせる。
    fn sync_running_registry(&self, cx: &mut Context<Self>) {
        let id = cx.entity_id();
        let registry = cx.default_global::<RunningRegistry>();
        let Some(root) = self.dest_cwd.clone() else {
            return;
        };
        let rows: Vec<(SharedString, Hsla, ThreadActivity)> = self
            .threads
            .iter()
            .map(|thread| (thread.name.clone(), thread.color, thread.activity()))
            .collect();
        registry.1.insert(id, (root, rows));
        registry.rebuild();
    }

    /// 現在アクティブなスレッド名（herd 下段の「focus 中 worktree」見出し・M14）。空パネルは None。
    pub fn active_thread_name(&self) -> Option<SharedString> {
        self.threads
            .get(self.active)
            .map(|thread| thread.name.clone())
    }

    /// いま選ばれているスレッドの添字（`statuses()` と同じ並び）。
    pub fn active_thread(&self) -> usize {
        self.active
    }

    /// いま選ばれているスレッドが話すエージェント（ラベル）。statusbar の使用量が読む（O11）。
    pub fn active_agent(&self) -> Option<SharedString> {
        self.threads
            .get(self.active)
            .map(|thread| thread.agent.clone())
    }

    /// いまのスレッドの使用量の鍵（エージェント + 動かしている場所 + 認証の環境・R08。statusbar の
    /// チップとポップオーバーの並び）。セッションが動いていれば立てた時にスレッドへ持たせた鍵、
    /// 無ければ今の宛先と設定で立てた時に付く鍵。描画から呼ぶので Host は呼ばない（場所は宛先を
    /// 受け取った時に控えた値）。
    pub fn active_usage_key(&self, cx: &App) -> Option<usage::UsageKey> {
        let thread = self.threads.get(self.active)?;
        Some(match (&thread.command_tx, &thread.usage_key) {
            (Some(_), Some(key)) => key.clone(),
            _ => self.prospective_usage_key(self.active, cx),
        })
    }

    /// 今の宛先（場所）と設定（`agent_servers.<id>.env`）でこのスレッドのセッションを立てた時に付く
    /// 鍵（[`Self::start_session`] と同じ作り方）。Host は呼ばない。
    fn prospective_usage_key(&self, thread_index: usize, cx: &App) -> usage::UsageKey {
        let agent = self
            .threads
            .get(thread_index)
            .map(|thread| thread.agent.clone())
            .unwrap_or_else(|| default_agent_name(cx));
        usage::UsageKey::for_agent(agent, self.dest_host_label.clone(), cx)
    }

    pub fn contains_thread(&self, id: &str) -> bool {
        self.threads.iter().any(|thread| thread.id == id)
    }

    /// Fleet の作業ペインへ埋め込むかどうか。埋め込み中は自前のスレッドタブ行を描かない。
    /// 値が変わった時だけ notify する（render の中から呼ばれても再描画が振動しない）。
    pub fn set_embedded(&mut self, embedded: bool, cx: &mut Context<Self>) {
        if self.embedded == embedded {
            return;
        }
        self.embedded = embedded;
        cx.notify();
    }

    pub fn active_color(&self) -> Hsla {
        self.threads
            .get(self.active)
            .map(|thread| thread.color)
            .unwrap_or_else(|| thread_color(0))
    }

    /// titlebar beacon / statusbar ドット用: (スレッド名, スレッド色, 状態) の一覧。
    /// UI-SPEC §3: 実行中スレッドの状態を窓上部から常に見えるようにする（BACKGROUND の原点痛点）。
    pub fn beacons(&self) -> Vec<(SharedString, Hsla, ThreadActivity)> {
        self.threads
            .iter()
            .map(|thread| (thread.name.clone(), thread.color, thread.activity()))
            .collect()
    }

    /// herd サイドバー（状態一覧・M14）向けの全スレッド要約。`beacons()` にエージェント種別と
    /// トークンを足したもの。プロジェクト（宛先）別グループは workspace 側が session を跨いで束ねる。
    pub fn statuses(&self) -> Vec<AgentStatus> {
        self.threads
            .iter()
            .map(|thread| {
                let activity = thread.activity();
                let just_finished = thread
                    .done_at
                    .is_some_and(|at| at.elapsed() < attention::FINISH_FLASH);
                // Working 中はライブ素材を合成（保存しない）。それ以外は遷移時に確定した digest。
                let digest = match activity {
                    ThreadActivity::Working => {
                        thread.live_digest().or_else(|| thread.digest.clone())
                    }
                    _ => thread.digest.clone(),
                };
                let (plan_done, plan_total) = thread.plan_progress();
                AgentStatus {
                    thread_id: SharedString::from(thread.id.clone()),
                    just_finished,
                    name: thread.name.clone(),
                    color: thread.color,
                    activity,
                    agent: thread.agent.clone(),
                    tokens_used: thread.tokens_used,
                    tokens_max: thread.tokens_max,
                    created_at_ms: thread.created_at_ms,
                    last_input_at_ms: thread.last_input_at_ms,
                    last_prompt: thread.last_prompt.clone(),
                    digest,
                    plan_done,
                    plan_total,
                    files_touched: thread.touched_files.len() as u32,
                    turn_elapsed_secs: matches!(
                        activity,
                        ThreadActivity::Working | ThreadActivity::Blocked
                    )
                    .then(|| thread.turn_started_at.map(|at| at.elapsed().as_secs()))
                    .flatten(),
                    muted: thread.muted,
                    tier2: thread.tier2.clone(),
                }
            })
            .collect()
    }

    /// エージェント別ミュートの切替（P2・herd 行の 🔕）。muted 中はこのスレッドの
    /// トースト/完了音/OS 通知を出さない（ニュースフィードには載る＝見えるが鳴らない）。
    /// DB にも残す（O12・以前は再起動で黙って解除されていた）。
    pub fn toggle_thread_mute(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(thread) = self.threads.get_mut(index) else {
            return;
        };
        thread.muted = !thread.muted;
        if let Some(storage) = &self.storage {
            if let Err(error) = storage.set_thread_muted(&thread.id, thread.muted) {
                eprintln!("スレッドのミュートを保存できない（再起動で戻る）: {error:#}");
            }
        }
        cx.notify();
    }

    /// 管制の要対応キュー（P3）向け: 承認待ちカードの素材。
    /// options は `(respond へ返す添字, 種別, 表示ラベル)` — 添字は ACP が広告した順そのまま。
    pub fn permission_card(&self, thread_index: usize) -> Option<PermissionCard> {
        let thread = self.threads.get(thread_index)?;
        let pending = thread.pending_permission.as_ref()?;
        Some(PermissionCard {
            id: SharedString::from(pending.remote_id.clone()),
            title: pending.title.clone(),
            options: pending
                .options
                .iter()
                .enumerate()
                .map(|(index, option)| {
                    (index, option.kind, SharedString::from(option.label.clone()))
                })
                .collect(),
            waited_secs: pending.since.elapsed().as_secs(),
            diff_files: pending.diffs.len(),
        })
    }

    /// 要対応（O12）向け: 質問待ちカードの素材（質問文と待ち時間）。答えはスレッドのカードで選ぶ
    /// （選択肢が複数フィールドにまたがり得るので、要対応のカードには並べない）。
    pub fn question_card(&self, thread_index: usize) -> Option<QuestionCard> {
        let thread = self.threads.get(thread_index)?;
        let pending = thread.pending_elicitation.as_ref()?;
        Some(QuestionCard {
            message: pending.message.clone(),
            waited_secs: pending.since.elapsed().as_secs(),
        })
    }

    /// スレッドの永続 id から今の添字を引く（OS 通知を押した時の行き先・O12）。
    /// 添字はタブを閉じるとずれるので、通知には id を持たせてここで引き直す。
    pub fn thread_position(&self, thread_id: &str) -> Option<usize> {
        self.thread_index_by_id(thread_id)
    }

    /// 永続 id のスレッドの色（通知の履歴が行の印に使う・O13）。閉じられていれば None。
    pub fn thread_color_by_id(&self, thread_id: &str) -> Option<Hsla> {
        self.thread_index_by_id(thread_id)
            .and_then(|index| self.threads.get(index))
            .map(|thread| thread.color)
    }

    /// 今の添字にあるスレッドの永続 id（[`Self::thread_position`] の逆）。宛先を覚えておく側
    /// （変更レビューの送り先メニュー・R07）は添字でなくこちらを持ち、送る直前に引き直す。
    pub fn thread_id(&self, thread_index: usize) -> Option<SharedString> {
        self.threads
            .get(thread_index)
            .map(|thread| SharedString::from(thread.id.clone()))
    }

    /// 承認待ちへ**任意スレッド**で応答する（管制のインライン許可/拒否・P3）。
    /// アクティブスレッドの承認カードと同じ一本道（checkpoint は受信時に記録済み）。
    pub fn respond_permission(
        &mut self,
        thread_index: usize,
        option_index: usize,
        cx: &mut Context<Self>,
    ) {
        let mut grants_changed = false;
        let mut always_allowed_connector_tool = None;
        if let Some(thread) = self.threads.get_mut(thread_index) {
            if let Some(pending) = thread.pending_permission.take() {
                let mut answer = option_index;
                // Chat の「このチャットでは以後許可」: 覚えるのは necoder 側で、エージェントには
                // **今回だけ**の許可として返す（常に許可を返すとエージェントが自分のモードを変える）。
                let chose_always = pending
                    .options
                    .get(option_index)
                    .is_some_and(|option| option.kind == PermissionKind::AllowAlways);
                // コネクタの道具の「常に許可」は設定へ覚える。エージェントには今回だけの許可で返す
                // （裁定は necoder が持ち続ける。設定で戻せるようにするため）。
                let connector_tool = settings_core::parse_connector_tool(&pending.title)
                    .map(|(key, tool)| (key.to_string(), tool.to_string()));
                if chose_always && connector_tool.is_some() {
                    always_allowed_connector_tool = connector_tool;
                    answer = pending
                        .options
                        .iter()
                        .position(|option| option.kind == PermissionKind::Allow)
                        .unwrap_or(option_index);
                } else if chose_always && thread.chat.is_some() {
                    if let Some(chat) = thread.chat.as_mut() {
                        for path in &pending.chat_grantable {
                            if !chat.write_grants.contains(path) {
                                chat.write_grants.push(path.clone());
                                grants_changed = true;
                            }
                        }
                    }
                    answer = pending
                        .options
                        .iter()
                        .position(|option| option.kind == PermissionKind::Allow)
                        .unwrap_or(option_index);
                }
                pending.respond.unbounded_send(answer).ok();
            }
        }
        if let Some((key, tool)) = always_allowed_connector_tool {
            let saved = settings::set_connector_tool_level(
                cx,
                &key,
                tool,
                settings_core::ConnectorToolLevel::Allow,
            );
            if let Err(error) = saved {
                eprintln!("コネクタの権限を保存できません: {error:#}");
            }
        }
        if grants_changed {
            self.persist_chat_state(thread_index);
        }
        self.sync_running_registry(cx);
        cx.notify();
    }

    /// Elicitation の選択肢を1つ押す（アクティブスレッド）。単一選択なら置き換え、複数選択なら
    /// **トグル**（押し直しで外れる）。「単一選択フィールドが 1 つだけ」の質問（4 択）は
    /// 選んだ瞬間に確定送信し、それ以外は選択を貯めて「これで回答」で確定する。
    fn choose_elicitation_option(
        &mut self,
        field_name: String,
        value: String,
        cx: &mut Context<Self>,
    ) {
        let submit_now = if let Some(thread) = self.threads.get_mut(self.active) {
            let Some(pending) = thread.pending_elicitation.as_mut() else {
                return;
            };
            let multi = pending
                .fields
                .iter()
                .find(|field| field.name == field_name)
                .is_some_and(|field| field.multi);
            let selected = pending.selections.entry(field_name).or_default();
            if multi {
                match selected.iter().position(|chosen| chosen == &value) {
                    Some(index) => {
                        selected.remove(index);
                    }
                    None => selected.push(value),
                }
            } else {
                *selected = vec![value];
            }
            // 複数選択は「選び終わった」がこちらから判らないので、必ず「これで回答」を待つ。
            !multi && pending.fields.len() == 1
        } else {
            return;
        };
        if submit_now {
            self.submit_elicitation(cx);
        } else {
            cx.notify();
        }
    }

    /// Elicitation を確定送信する（アクティブスレッド・全フィールドが答え済みの時のみ Accept を返す）。
    fn submit_elicitation(&mut self, cx: &mut Context<Self>) {
        self.submit_elicitation_at(self.active, cx);
    }

    /// `thread_index` の質問を確定送信する。答えていない質問が残っていれば何もせず false。
    fn submit_elicitation_at(&mut self, thread_index: usize, cx: &mut Context<Self>) -> bool {
        let Some(thread) = self.threads.get_mut(thread_index) else {
            return false;
        };
        let Some(answers) = thread
            .pending_elicitation
            .as_ref()
            .and_then(PendingElicitation::answers)
        else {
            return false; // 答えていない質問がある＝まだ確定しない
        };
        if let Some(pending) = thread.pending_elicitation.take() {
            pending.respond.unbounded_send(Some(answers)).ok();
        }
        self.sync_running_registry(cx);
        cx.notify();
        true
    }

    /// 自由入力欄の文字が変わった（O17）。写しを更新して描き直す（「これで回答」の有効/無効が変わる）。
    fn note_custom_answer(
        &mut self,
        thread_id: &str,
        field_name: &str,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self
            .thread_index_by_id(thread_id)
            .and_then(|index| self.threads[index].pending_elicitation.as_mut())
        else {
            return;
        };
        if pending.custom_texts.get(field_name) != Some(&text) {
            pending.custom_texts.insert(field_name.to_string(), text);
            cx.notify();
        }
    }

    /// 自由入力欄の Enter（O17）: その質問を確定する。確定したら入力欄はカードと一緒に消えるので、
    /// フォーカスを composer へ戻す（迷子にするとキーが届かない）。
    fn submit_elicitation_from_input(&mut self, thread_id: &str, cx: &mut Context<Self>) {
        let Some(index) = self.thread_index_by_id(thread_id) else {
            return;
        };
        if !self.submit_elicitation_at(index, cx) {
            return;
        }
        let composer = self.composer.read(cx).focus_handle(cx);
        if let Some(window) = cx.active_window() {
            // Err = 窓が閉じた。戻す先も無い。
            window
                .update(cx, |_, window, cx| window.focus(&composer, cx))
                .ok();
        }
    }

    /// アクティブスレッドの質問カードの自由入力欄にフォーカスがあるか。
    fn elicitation_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.threads
            .get(self.active)
            .and_then(|thread| thread.pending_elicitation.as_ref())
            .is_some_and(|pending| {
                pending
                    .custom_inputs
                    .values()
                    .any(|input| input.read(cx).focus_handle(cx).contains_focused(window, cx))
            })
    }

    /// カードを押して質問が片付いた時、自由入力欄に居たフォーカスを composer へ戻す。
    fn refocus_after_elicitation(
        &self,
        input_had_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let resolved = self
            .threads
            .get(self.active)
            .is_none_or(|thread| thread.pending_elicitation.is_none());
        if input_had_focus && resolved {
            self.focus_composer(window, cx);
        }
    }

    /// Elicitation に答えない（Decline）。カードを畳み、エージェントには「回答なし」を返す。
    fn decline_elicitation(&mut self, cx: &mut Context<Self>) {
        if let Some(thread) = self.threads.get_mut(self.active) {
            if let Some(pending) = thread.pending_elicitation.take() {
                pending.respond.unbounded_send(None).ok();
            }
        }
        self.sync_running_registry(cx);
        cx.notify();
    }

    /// Done ラッチを**明示確認**で落とす（Done→Idle の確認済み遷移・P3。herdr の done/idle 区別）。
    /// スレッドを開かなくても管制のキューから「確認」で消せる。
    pub fn mark_done_seen(&mut self, thread_index: usize, cx: &mut Context<Self>) {
        self.mark_thread_viewed(thread_index, cx);
    }

    /// 人がそのスレッドを見た: 未確認の印を消し、workspace へ知らせる（通知を既読にする）。
    /// あなた待ちは答えるまで残る（`activity()` が承認・質問を先に見る）。
    pub fn mark_thread_viewed(&mut self, thread_index: usize, cx: &mut Context<Self>) {
        let is_active = thread_index == self.active;
        let Some(thread) = self.threads.get_mut(thread_index) else {
            return;
        };
        let cleared = thread.done.take().is_some();
        thread.done_at = None;
        let thread_id = SharedString::from(thread.id.clone());
        if is_active {
            self.viewed_thread = Some(thread_id.to_string());
        }
        if cleared {
            self.persist_unseen_changes();
            self.sync_running_registry(cx);
            cx.notify();
        }
        cx.emit(PanelEvent::ThreadViewed { thread_id, cleared });
    }

    /// id で指定して「見た」にする（通知の履歴の行を既読にした時）。閉じたスレッドなら何もしない。
    pub fn mark_thread_viewed_by_id(&mut self, thread_id: &str, cx: &mut Context<Self>) {
        if let Some(index) = self.thread_index_by_id(thread_id) {
            self.mark_thread_viewed(index, cx);
        }
    }

    /// このパネルの未確認をすべて消す（通知の履歴の「すべて既読」）。あなた待ちは答えるまで残る。
    pub fn mark_all_done_seen(&mut self, cx: &mut Context<Self>) {
        for index in 0..self.threads.len() {
            if self.threads[index].done.is_some() {
                self.mark_thread_viewed(index, cx);
            }
        }
    }

    /// 変わった未確認の印を DB へ書く（再起動を越えて残す）。読めなくても動作は止めない。
    fn persist_unseen_changes(&mut self) {
        let Some(storage) = self.storage.clone() else {
            return;
        };
        for thread in &mut self.threads {
            if thread.persisted_unseen == thread.done {
                continue;
            }
            thread.persisted_unseen = thread.done;
            let interrupted = thread.done.map(|reason| reason == TurnEnd::Interrupted);
            if let Err(error) = storage.set_thread_unseen(&thread.id, interrupted) {
                eprintln!("未確認の印を保存できない（再起動で消えます）: {error:#}");
            }
        }
    }

    /// 描画のたびに呼ぶ: 画面に出ているスレッドを、少し留まったら「見た」にする。
    /// 素通りでは消さない（⌃Tab で通り過ぎただけのタブは未確認のまま）。`was_visible` が偽なら
    /// 画面の外から戻ってきたので、同じスレッドでも見直したものとして数える。
    fn note_thread_on_screen(&mut self, was_visible: bool, cx: &mut Context<Self>) {
        if !was_visible || !self.window_active {
            self.viewed_thread = None;
        }
        if !self.window_active {
            return;
        }
        let Some(thread) = self.threads.get(self.active) else {
            return;
        };
        let already_viewed = self.viewed_thread.as_deref() == Some(thread.id.as_str());
        if (already_viewed && thread.done.is_none())
            || self.view_pending.as_deref() == Some(thread.id.as_str())
        {
            return;
        }
        let thread_id = thread.id.clone();
        self.view_pending = Some(thread_id.clone());
        cx.spawn(async move |panel, cx| {
            cx.background_executor().timer(VIEW_DWELL).await;
            let _ = panel.update(cx, |panel, cx| {
                if panel.view_pending.as_deref() == Some(thread_id.as_str()) {
                    panel.view_pending = None;
                }
                let on_screen = panel.is_visibly_active()
                    && panel
                        .threads
                        .get(panel.active)
                        .is_some_and(|thread| thread.id == thread_id);
                if on_screen {
                    panel.mark_thread_viewed(panel.active, cx);
                }
            });
        })
        .detach();
    }

    /// そのスレッドを今見ているか（今届いた通知を既読で積むかの判定）。
    pub fn is_thread_on_screen(&self, thread_id: &str) -> bool {
        self.is_visibly_active()
            && self
                .threads
                .get(self.active)
                .is_some_and(|thread| thread.id == thread_id)
    }

    /// このパネルの全スレッドの件数（確認待ちの印と集計の素）。
    pub fn attention_counts(&self) -> AttentionCounts {
        let mut counts = AttentionCounts::default();
        for thread in &self.threads {
            counts.add_activity(thread.activity());
        }
        counts
    }

    /// herd 行 / ⌘O から特定スレッドをアクティブにする（M14 focus-follows の入口）。index は
    /// `statuses()`/`beacons()` の並び（＝タブ順）に一致する。範囲外・現在アクティブは no-op。
    pub fn focus_thread(&mut self, index: usize, cx: &mut Context<Self>) {
        self.switch_thread(index, cx);
        // 狙って開いた＝見た（⌃Tab の素通りと違って留まるのを待たない）。
        self.mark_thread_viewed(index, cx);
    }

    /// 表示するスレッドを替える。`focus_thread` と違って「見た」にしない（素通りで未確認を消さない）。
    pub fn select_thread(&mut self, index: usize, cx: &mut Context<Self>) {
        self.switch_thread(index, cx);
    }

    /// スレッドの transcript 末尾 `max` 件を (bullet, text) で返す（編隊グリッドの Agent セル・M14 #3）。
    /// bullet = ⏺ ステップ/本文 / ✳ 思考 / ▸ ユーザー / ⟲ checkpoint。空スレッドは空 Vec。
    pub fn transcript_lines(
        &self,
        thread_index: usize,
        max: usize,
    ) -> Vec<(SharedString, SharedString)> {
        let Some(thread) = self.threads.get(thread_index) else {
            return Vec::new();
        };
        let skip = thread.entries.len().saturating_sub(max);
        thread
            .entries
            .iter()
            .skip(skip)
            .map(|entry| {
                let (bullet, text): (&str, SharedString) = match entry {
                    Entry::User(text) => ("▸", text.clone()),
                    Entry::AutoPrompt(auto) => ("◇", auto.text.clone()),
                    Entry::Thinking(text) => ("✳", text.clone()),
                    Entry::Step { tool, result, .. } => {
                        ("⏺", result.clone().unwrap_or_else(|| tool.clone()))
                    }
                    Entry::Agent(text) => ("⏺", text.clone()),
                    Entry::Checkpoint { label, .. } => ("⟲", label.clone()),
                    Entry::Notice(text) => ("—", text.clone()),
                    Entry::Shell(run) => ("!", run.command.clone()),
                };
                (SharedString::from(bullet), text)
            })
            .collect()
    }

    /// 本文テキストを**選択可能**にして描く（M13・transcript ドラッグ選択の部品）。
    /// `base_highlights`（markdown の装飾など）に加え、選択範囲だけ背景（スレッド色）を
    /// `combine_highlights` で重ねる（重なりは端点スイープで非重複ランへ畳まれる＝入れ子強調も安全）。
    /// layout を registry へ登録し、マウスイベントのヒットテストに使う。リージョンの同一性は
    /// 登録順ではなく [`RegionId`]（エントリ index + ブロック連番 = 画面順）。
    fn push_selectable(
        &self,
        text: SharedString,
        base_highlights: Vec<(Range<usize>, HighlightStyle)>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        self.push_selectable_with_links(text, base_highlights, Rc::new(Vec::new()), cx)
    }

    /// リンク付きの選択可能テキスト。`links` の byte 範囲は `text` 基準（クリックのヒットテスト用）。
    fn push_selectable_with_links(
        &self,
        text: SharedString,
        base_highlights: Vec<(Range<usize>, HighlightStyle)>,
        links: Rc<Vec<TranscriptLink>>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let id = self.transcript_region_cursor.get();
        self.transcript_region_cursor.set(RegionId {
            item: id.item,
            sub: id.sub + 1,
        });
        // 検索の強調はここで足す（transcript の文字は全部この 1 か所を通る）。キャッシュ鍵の
        // 計算より前に混ぜるので、検索語が変われば作り直される。
        let mut base_highlights = base_highlights;
        base_highlights.extend(self.transcript_search_highlights(id.item, text.as_ref()));
        let occurrence = {
            let mut cache = self.styled_text_cache.borrow_mut();
            let next = cache.occurrences.entry(id).or_default();
            let occurrence = *next;
            *next += 1;
            occurrence
        };
        let selection = self.region_selection(id, text.len()).map(|range| {
            (
                range,
                HighlightStyle {
                    background_color: Some(self.active_color().alpha(0.30)),
                    ..Default::default()
                },
            )
        });
        let mut style_hasher = DefaultHasher::new();
        base_highlights.hash(&mut style_hasher);
        let key = StyledTextCacheKey {
            content: content_cache_key(text.as_ref()),
            styles_hash: style_hasher.finish(),
            styles_len: base_highlights.len(),
            region: id,
            occurrence,
        };
        let cached = {
            let cache = self.styled_text_cache.borrow();
            if let Some((cached_text, cached_highlights, styled)) = cache.items.get(&key) {
                if cached_text == &text && cached_highlights == &base_highlights {
                    Some(styled.clone())
                } else {
                    None
                }
            } else {
                None
            }
        };
        let styled = cached.unwrap_or_else(|| {
            let styled_text = text.clone();
            let styled_highlights = base_highlights.clone();
            let styled = cx.new(move |_cx| CachedStyledTextView {
                text: styled_text,
                base_highlights: styled_highlights,
                selection: None,
                layout: TextLayout::default(),
            });
            if text.len() > TRANSCRIPT_CACHE_SOURCE_BYTES {
                return styled;
            }
            let mut cache = self.styled_text_cache.borrow_mut();
            while cache.order.len() >= StyledTextEntityCache::CAPACITY
                || cache.order.iter().map(|key| key.content.len).sum::<usize>() + text.len()
                    > TRANSCRIPT_CACHE_SOURCE_BYTES
            {
                if let Some(expired) = cache.order.pop_front() {
                    cache.items.remove(&expired);
                }
            }
            cache.order.push_back(key);
            cache
                .items
                .insert(key, (text.clone(), base_highlights, styled.clone()));
            styled
        });
        styled.update(cx, |styled, cx| {
            styled.set_selection(selection, cx);
        });
        let bounds = Rc::new(Cell::new(None));
        self.transcript_regions.borrow_mut().push(SelectableRegion {
            id,
            text,
            styled: styled.clone(),
            bounds: bounds.clone(),
            links,
        });
        RecordedBounds {
            child: styled.into_any_element(),
            bounds,
        }
        .into_any_element()
    }

    /// 装飾なしの選択可能テキスト（プレーンなエントリ用）。
    fn selectable_text(&self, text: SharedString, cx: &mut Context<Self>) -> gpui::AnyElement {
        self.push_selectable(text, Vec::new(), cx)
    }

    /// 解決結果を覚えておくトークン数の上限（超えたら捨てて引き直す）。
    const LINK_RESOLUTION_CAPACITY: usize = 4096;

    /// リンク検出つきの素テキスト（ツールの引数行など、markdown を通らない 1 行用）。
    fn linked_text(&self, text: SharedString, cx: &mut Context<Self>) -> gpui::AnyElement {
        let links = self.transcript_links(text.as_ref(), &[]);
        let highlights = self.link_highlights(&links);
        self.push_selectable_with_links(text, highlights, links, cx)
    }

    /// 1 ブロックぶんの本文からリンクを拾って解決する（結果は本文 hash でキャッシュ）。
    ///
    /// 順番が大事: **markdown リンク（`[text](dest)`）を先に**取る。実測（2026-09-16）では
    /// エージェントの引用の主流がこの形で、本文には表示テキストしか出ないため、素のトークン走査
    /// だけでは行き先を失う。素のトークンは markdown リンクと重ならないものだけ足す。
    fn transcript_links(&self, text: &str, spans: &[markdown::Span]) -> Rc<Vec<TranscriptLink>> {
        if text.is_empty() {
            return Rc::new(Vec::new());
        }
        let key = content_cache_key(text);
        if let Some((cached_text, links)) = self.link_cache.borrow().items.get(&key) {
            if cached_text.as_ref() == text {
                return links.clone();
            }
        }
        let mut links: Vec<TranscriptLink> = Vec::new();
        for span in spans {
            let markdown::SpanKind::Link { destination } = &span.kind else {
                continue;
            };
            let Some(target) = ui::links::parse_target(destination) else {
                continue;
            };
            if let Some(destination) = self.resolve_link_target(&target) {
                links.push(TranscriptLink {
                    range: span.range.clone(),
                    destination,
                });
            }
        }
        for found in ui::links::find_links(text) {
            let overlaps = links.iter().any(|link| {
                link.range.start < found.range.end && found.range.start < link.range.end
            });
            if overlaps {
                continue;
            }
            if let Some(destination) = self.resolve_link_target(&found.target) {
                links.push(TranscriptLink {
                    range: found.range,
                    destination,
                });
            }
        }
        links.sort_by_key(|link| link.range.start);
        let links = Rc::new(links);
        if text.len() > TRANSCRIPT_CACHE_SOURCE_BYTES {
            return links;
        }
        let mut cache = self.link_cache.borrow_mut();
        while cache.order.len() >= TranscriptLinkCache::CAPACITY
            || cache.order.iter().map(|key| key.len).sum::<usize>() + text.len()
                > TRANSCRIPT_CACHE_SOURCE_BYTES
        {
            if let Some(expired) = cache.order.pop_front() {
                cache.items.remove(&expired);
            }
        }
        cache.order.push_back(key);
        cache
            .items
            .insert(key, (SharedString::from(text.to_owned()), links.clone()));
        links
    }

    /// 検出結果を「開ける行き先」へ。解決できなければ `None` = リンクにしない。
    fn resolve_link_target(&self, target: &ui::links::LinkTarget) -> Option<LinkDestination> {
        match target {
            ui::links::LinkTarget::Url(url) => Some(LinkDestination::Url(url.clone().into())),
            ui::links::LinkTarget::Path { path, line, column } => Some(LinkDestination::File {
                path: self.resolve_link_path(path)?,
                line: *line,
                column: *column,
            }),
        }
    }

    /// トークン → 実ファイル（memo つき）。宛先が変わると [`Self::forget_link_resolutions`] で捨てる。
    fn resolve_link_path(&self, token: &str) -> Option<PathBuf> {
        if let Some(cached) = self.link_resolutions.borrow().get(token) {
            return cached.clone();
        }
        let resolved = self.resolve_link_path_uncached(token);
        let mut resolutions = self.link_resolutions.borrow_mut();
        // タイプライタ表示は 1 文字ずつ本文が伸びるので、途中の断片（`crates/agent_pa`）まで
        // 解けなかった記録が溜まる。idle メモリも予算対象（CLAUDE.md）なので上限で畳む。
        if resolutions.len() >= Self::LINK_RESOLUTION_CAPACITY {
            resolutions.clear();
        }
        resolutions.insert(token.to_string(), resolved.clone());
        resolved
    }

    /// 解決規則（上から）:
    /// 1. プロジェクト索引（`context_files` = @mention と同じ一覧）に**一意に**当たる
    ///    — 裸の `agent_panel.rs` はここで効く。`lib.rs` のように複数当たるものはリンクにしない
    /// 2. 絶対パス / `~` — ローカル宛先なら実在を確かめる（他プロジェクトのファイルもここで開ける）
    /// 3. ルート相対で実在する — 索引に無い（gitignore 済み・生成物）ファイルの救済
    ///
    /// リモート宛先ではローカルの fs を触らない（別マシンのパスをこちらで stat しても意味が無い）。
    fn resolve_link_path_uncached(&self, token: &str) -> Option<PathBuf> {
        let root = self.dest_cwd.as_ref()?;
        let local = !self.dest_host.is_remote();
        let candidate = Path::new(token);
        if candidate.is_absolute() {
            return (!local || candidate.is_file()).then(|| candidate.to_path_buf());
        }
        if let Some(rest) = token.strip_prefix("~/") {
            if !local {
                return None; // リモートの ~ はこちらの home ではない
            }
            let expanded = paths::home_dir()?.join(rest);
            return expanded.is_file().then_some(expanded);
        }
        let suffix = format!("/{token}");
        let mut hit: Option<&SharedString> = None;
        for entry in &self.context_files {
            if entry.as_ref() == token {
                hit = Some(entry);
                break;
            }
            if entry.ends_with(suffix.as_str()) {
                if hit.is_some() {
                    return None; // 曖昧（`lib.rs` が 4 つ等）= どれとも決められないので開かない
                }
                hit = Some(entry);
            }
        }
        if let Some(hit) = hit {
            return Some(root.join(hit.as_ref()));
        }
        if !local {
            return None;
        }
        let relative = root.join(token);
        relative.is_file().then_some(relative)
    }

    /// 宛先プロジェクトが変わった／索引が届いた = 解決結果を捨てる（別ルートで解決し直す）。
    fn forget_link_resolutions(&self) {
        self.link_resolutions.borrow_mut().clear();
        let mut cache = self.link_cache.borrow_mut();
        cache.items.clear();
        cache.order.clear();
    }

    /// リンクの見た目。**色は増やさない** — markdown リンクと同じ syn-fn + 1px 下線（UI-SPEC §1.3）。
    fn link_highlights(&self, links: &[TranscriptLink]) -> Vec<(Range<usize>, HighlightStyle)> {
        let color = self.theme.syntax.function;
        links
            .iter()
            .map(|link| {
                (
                    link.range.clone(),
                    HighlightStyle {
                        color: Some(color),
                        underline: Some(gpui::UnderlineStyle {
                            thickness: px(1.),
                            color: Some(color),
                            wavy: false,
                        }),
                        ..Default::default()
                    },
                )
            })
            .collect()
    }

    /// 座標の真下にあるリンク。`index_for_position` が `Err`（= テキストの外）の時は拾わない
    /// ＝ 行末の余白をクリックしても最後のリンクが暴発しない。
    fn link_at(
        &self,
        position: gpui::Point<gpui::Pixels>,
        cx: &App,
    ) -> Option<(RegionId, Range<usize>, LinkDestination)> {
        // 画面順に並べ替える必要は無い（矩形に入っているかだけを見る。計測専用で積まれた重複は
        // bounds を持たないので自然に外れる）。hover の度に走るので、ここは素直に線形で回す。
        let regions = self.transcript_regions.borrow();
        for region in regions.iter() {
            if region.links.is_empty() {
                continue;
            }
            let Some(bounds) = region.bounds.get() else {
                continue;
            };
            if !bounds.contains(&position) {
                continue;
            }
            let layout = &region.styled.read(cx).layout;
            let Ok(offset) = layout.index_for_position(position) else {
                return None;
            };
            return region
                .links
                .iter()
                .find(|link| link.range.contains(&offset))
                .map(|link| (region.id, link.range.clone(), link.destination.clone()));
        }
        None
    }

    /// リンクを開く。ファイルは workspace（タブ/ジャンプ/既定アプリの判断を持つ側）へ委ねる。
    fn activate_link(&mut self, destination: LinkDestination, cx: &mut Context<Self>) {
        match destination {
            LinkDestination::Url(url) => cx.emit(PanelEvent::OpenUrlRequest { url }),
            LinkDestination::File { path, line, column } => {
                cx.emit(PanelEvent::OpenPathRequest { path, line, column })
            }
        }
    }

    /// リージョンに掛かる選択 byte range（無ければ None。offset はヒットテスト由来 = char 境界保証）。
    fn region_selection(&self, region: RegionId, len: usize) -> Option<Range<usize>> {
        let (start, end) = self.transcript_selection.as_ref()?.normalized();
        if region < start.region || region > end.region {
            return None;
        };
        let from = if region == start.region {
            start.offset.min(len)
        } else {
            0
        };
        let to = if region == end.region {
            end.offset.min(len)
        } else {
            len
        };
        (from < to).then(|| from..to)
    }

    /// マウス位置 → transcript 上の選択点。リージョンの隙間は直前リージョンの末尾へ丸める。
    /// 走査は**画面順**（id 順）で、描かれたリージョンだけを見る: `list` が高さを測るためだけに
    /// 描いたリージョンは画面のどこにも無いので、位置を持たない（＝踏むと落ちる）。
    fn transcript_point_at(
        &self,
        position: gpui::Point<gpui::Pixels>,
        cx: &App,
    ) -> Option<TranscriptPoint> {
        let regions = self.transcript_regions.borrow();
        let mut previous_end: Option<TranscriptPoint> = None;
        for index in ordered_region_indices(&regions) {
            let region = &regions[index];
            let Some(bounds) = region.bounds.get() else {
                continue; // 計測だけされたリージョン = 画面に出ていない
            };
            if position.y < bounds.top() {
                // このリージョンより上 = 直前の末尾（最上部より上なら先頭）。
                return Some(previous_end.unwrap_or(TranscriptPoint {
                    region: region.id,
                    offset: 0,
                }));
            }
            if position.y <= bounds.bottom() {
                // bounds があるリージョンは paint 済み = TextLayout も prepaint 済み。
                let layout = &region.styled.read(cx).layout;
                let offset = match layout.index_for_position(position) {
                    Ok(index) | Err(index) => index.min(region.text.len()),
                };
                return Some(TranscriptPoint {
                    region: region.id,
                    offset,
                });
            }
            previous_end = Some(TranscriptPoint {
                region: region.id,
                offset: region.text.len(),
            });
        }
        previous_end
    }

    /// 選択テキストを結合して返す（エントリ間は空行区切り）。空選択は None。
    fn transcript_selected_text(&self) -> Option<String> {
        let (start, end) = self.transcript_selection.as_ref()?.normalized();
        if start == end {
            return None;
        }
        let regions = self.transcript_regions.borrow();
        let mut parts = Vec::new();
        for index in ordered_region_indices(&regions) {
            let region = &regions[index];
            if region.id < start.region || region.id > end.region {
                continue;
            }
            let text = region.text.as_ref();
            let from = if region.id == start.region {
                start.offset.min(text.len())
            } else {
                0
            };
            let to = if region.id == end.region {
                end.offset.min(text.len())
            } else {
                text.len()
            };
            if from < to {
                parts.push(text[from..to].to_string());
            }
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("\n\n"))
        }
    }

    /// point を含む「単語」の範囲（同一 region 内）。ダブルクリック選択用。
    fn transcript_word_span(&self, point: TranscriptPoint) -> (TranscriptPoint, TranscriptPoint) {
        let regions = self.transcript_regions.borrow();
        let Some(region) = regions.iter().find(|region| region.id == point.region) else {
            return (point, point);
        };
        let (start, end) = word_range_in(region.text.as_ref(), point.offset);
        (
            TranscriptPoint {
                region: point.region,
                offset: start,
            },
            TranscriptPoint {
                region: point.region,
                offset: end,
            },
        )
    }

    /// region 全体（＝その markdown ブロック / 段落）の範囲。トリプルクリック選択用。
    fn transcript_region_span(&self, region: RegionId) -> (TranscriptPoint, TranscriptPoint) {
        let regions = self.transcript_regions.borrow();
        let length = regions
            .iter()
            .find(|candidate| candidate.id == region)
            .map(|region| region.text.len())
            .unwrap_or(0);
        (
            TranscriptPoint { region, offset: 0 },
            TranscriptPoint {
                region,
                offset: length,
            },
        )
    }

    fn on_transcript_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 出力欄自身へフォーカスを置く。以前は bubble 先の root が composer を focus し、
        // ⌘C の成否が composer 側の選択状態に左右されていた。
        self.transcript_focus.focus(window, cx);
        // リンクの上で押したことを覚える（開くのは up。ドラッグ選択の起点は従来どおり残す）。
        self.pressed_link = self
            .link_at(event.position, cx)
            .filter(|_| event.click_count == 1)
            .map(|(region, range, _)| (region, range));
        let point = self.transcript_point_at(event.position, cx);
        // ダブルクリック=単語 / トリプル=そのブロック（段落）を選択（エディタ/ブラウザの所作・2026-08-18）。
        // 単一クリックは従来どおりキャレットを置き、ドラッグ選択の起点にする（`selecting = true`）。
        // 語/ブロック選択は `selecting = false`（確定選択＝そのままドラッグで広げない）。
        let selection = point.map(|point| match event.click_count {
            2 => {
                let (start, end) = self.transcript_word_span(point);
                TranscriptSelection {
                    start,
                    end,
                    selecting: false,
                }
            }
            count if count >= 3 => {
                let (start, end) = self.transcript_region_span(point.region);
                TranscriptSelection {
                    start,
                    end,
                    selecting: false,
                }
            }
            _ => TranscriptSelection {
                start: point,
                end: point,
                selecting: true,
            },
        });
        self.transcript_selection = selection;
        // root の「どこをクリックしても composer を focus」へ流さない。
        cx.stop_propagation();
        cx.notify();
    }

    fn on_transcript_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // リンクの上に居るか（カーソル形状のためだけ）。変わった時しか notify しない。
        let hovered = self
            .link_at(event.position, cx)
            .map(|(region, range, _)| (region, range));
        if self.hovered_link != hovered {
            self.hovered_link = hovered;
            cx.notify();
        }
        if !self
            .transcript_selection
            .as_ref()
            .is_some_and(|selection| selection.selecting)
        {
            return;
        }
        self.transcript_drag_position = Some(event.position);
        let point = self.transcript_point_at(event.position, cx);
        if let (Some(selection), Some(point)) = (self.transcript_selection.as_mut(), point) {
            if selection.end != point {
                selection.end = point;
                cx.notify();
            }
        }
        // ビュー外へ引っ張ったら、押している間スクロールし続ける（下=末尾側 / 上=先頭側）。
        if self.transcript_drag_overshoot(event.position) != gpui::px(0.) {
            self.start_transcript_autoscroll(cx);
        }
    }

    fn on_transcript_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.transcript_drag_position = None;
        let clicked_without_dragging = self
            .transcript_selection
            .as_ref()
            .is_none_or(|selection| selection.start == selection.end);
        if let Some(selection) = self.transcript_selection.as_mut() {
            selection.selecting = false;
            if selection.start == selection.end {
                self.transcript_selection = None; // ただのクリック = 選択なし
            }
            cx.notify();
        }
        // 押した時と同じリンクの上で離した時だけ開く（範囲選択のドラッグでは開かない）。
        if let Some((region, range)) = self.pressed_link.take() {
            if clicked_without_dragging {
                let released = self.link_at(event.position, cx);
                if let Some((hit_region, hit_range, destination)) = released {
                    if hit_region == region && hit_range == range {
                        self.activate_link(destination, cx);
                    }
                }
            }
        }
    }

    /// ポインタの transcript ビューポートからの上下はみ出し量。ビュー内（未描画含む）は 0。
    fn transcript_drag_overshoot(&self, position: gpui::Point<gpui::Pixels>) -> gpui::Pixels {
        let viewport = self.transcript_list.viewport_bounds();
        if viewport.size.height <= gpui::px(0.) {
            return gpui::px(0.);
        }
        if position.y < viewport.top() {
            position.y - viewport.top()
        } else if position.y > viewport.bottom() {
            position.y - viewport.bottom()
        } else {
            gpui::px(0.)
        }
    }

    /// ドラッグ自動スクロールの tick ループを起動する（既に走っていれば何もしない）。
    fn start_transcript_autoscroll(&mut self, cx: &mut Context<Self>) {
        if self.transcript_autoscroll_running {
            return;
        }
        self.transcript_autoscroll_running = true;
        cx.spawn(async move |panel, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(33))
                .await;
            let keep_going = panel
                .update(cx, |panel, cx| panel.transcript_autoscroll_tick(cx))
                .unwrap_or(false);
            if !keep_going {
                break;
            }
        })
        .detach();
    }

    /// 自動スクロール 1 tick: はみ出し量に比例してリストを送り、選択端を追従させる。
    /// region 層は前フレームの可視域なので、端まで選択 → 次 tick でさらに延びる。
    /// 続行するなら true（選択終了・ビュー内復帰で自然停止）。
    fn transcript_autoscroll_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let selecting = self
            .transcript_selection
            .as_ref()
            .is_some_and(|selection| selection.selecting);
        let overshoot = match self.transcript_drag_position {
            Some(position) if selecting => self.transcript_drag_overshoot(position),
            _ => gpui::px(0.),
        };
        if overshoot == gpui::px(0.) {
            self.transcript_autoscroll_running = false;
            return false;
        }
        // 遠くへ引くほど速く（tick あたり最大 48px）。
        let step = f32::from(overshoot).clamp(-96.0, 96.0) * 0.5;
        self.transcript_list.scroll_by(gpui::px(step));
        if let Some(position) = self.transcript_drag_position {
            let point = self.transcript_point_at(position, cx);
            if let (Some(selection), Some(point)) = (self.transcript_selection.as_mut(), point) {
                selection.end = point;
            }
        }
        cx.notify();
        true
    }

    /// transcript 選択の ⌘C（M13）。⌘C は keymap で `editor_view::Copy` に解決され、フォーカスを
    /// 持つ composer に**先に**届く（GPUI の action ディスパッチは leaf→root・action は key_down より前）。
    /// composer は空選択なら `cx.propagate()` で譲るので、transcript を選択中なら root の此処が受けて
    /// コピーする。選択が無ければ更に上位へ譲る（他の Copy 利用者を邪魔しない）。
    fn on_copy_selection(
        &mut self,
        _: &editor_view::Copy,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(text) = self.transcript_selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        } else {
            cx.propagate();
        }
    }

    /// transcript にフォーカスがある時の ⌘A。composer がフォーカス中なら EditorView が先に
    /// 消費するため、通常の入力欄の全選択はそのまま保たれる。
    fn on_select_all_transcript(
        &mut self,
        _: &editor_view::SelectAll,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let regions = self.transcript_regions.borrow();
        let ordered = ordered_region_indices(&regions);
        let (Some(&first), Some(&last)) = (ordered.first(), ordered.last()) else {
            cx.propagate();
            return;
        };
        self.transcript_selection = Some(TranscriptSelection {
            start: TranscriptPoint {
                region: regions[first].id,
                offset: 0,
            },
            end: TranscriptPoint {
                region: regions[last].id,
                offset: regions[last].text.len(),
            },
            selecting: false,
        });
        drop(regions);
        cx.notify();
    }

    /// パネル全域のキー: Esc で transcript 選択解除／実行中なら中断（⌘C は `on_copy_selection` 側）。
    fn on_panel_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        if keystroke.key == "escape" {
            // スレッドのメニューが開いていれば、まずそれを閉じる（ターンは止めない）。
            if self.close_thread_menu(cx) || self.close_link_menu(cx) {
                cx.stop_propagation();
                return;
            }
            // 検索バーが開いていれば、まずそれを閉じる（読むのを邪魔している物から順に畳む）。
            if self.transcript_search_open() {
                self.close_transcript_search(window, cx);
                return;
            }
            // 選択の解除が先（transcript を読んでいる最中の Esc でターンを止めない）。
            if self.transcript_selection.take().is_some() {
                cx.notify();
                return;
            }
            // `!` で走らせたコマンドがあれば、まずそれを止める（人が自分で起こした物が先。
            // エージェントのターンはもう一度 Esc で止まる）。
            if self.stop_shell_runs(self.active, cx) {
                cx.stop_propagation();
                return;
            }
            // 実行中なら Esc = 中断（Claude Code / Zed と同じ体感）。
            if self
                .threads
                .get(self.active)
                .is_some_and(|thread| thread.running)
            {
                self.cancel_turn(self.active, cx);
                cx.stop_propagation();
            }
        }
    }

    /// 実行中のターンを中断する。ACP の `session/cancel` を送り、エージェントが
    /// `StopReason::Cancelled` を返すのを待つ（＝`TurnEnded { Interrupted }` で畳まれる）。
    ///
    /// **送信できなかったときはローカルで畳む**のが肝。セッションが既に死んでいると通知は
    /// どこにも届かず、待っても終端イベントは来ない＝「稼働中」に取り残される（M14 の実バグ）。
    pub fn cancel_turn(&mut self, thread_index: usize, cx: &mut Context<Self>) {
        // 預かった送信はエージェントに届いていないので、ここでターンを終える。
        if self
            .threads
            .get_mut(thread_index)
            .filter(|thread| thread.running)
            .is_some_and(Thread::drop_held_prompt)
        {
            self.on_event(
                thread_index,
                AgentEvent::TurnEnded {
                    reason: TurnEnd::Interrupted,
                },
                cx,
            );
            return;
        }
        let sent = self
            .threads
            .get(thread_index)
            .filter(|thread| thread.running)
            .and_then(|thread| thread.command_tx.as_ref())
            .is_some_and(|command_tx| {
                command_tx
                    .unbounded_send(acp_client::SessionCommand::Cancel)
                    .is_ok()
            });
        if sent {
            // 応答（Cancelled）を待つ。UI は稼働中のまま＝二重押しは無害。
            return;
        }
        self.abandon_turn(thread_index, &i18n::t!("agent.err_cancel_session_lost"), cx);
    }

    /// 「再ログインが必要」カードの再接続: 直近のユーザー指示を**同じ ACP セッション**へ送り直す
    /// （ユーザーがターミナルで再ログインした後に押す想定）。adapter がこの prompt を機に Claude
    /// セッションを resume 付きで作り直すので会話の文脈は続く。送信路が既に無ければ
    /// [`Self::send_prompt_text`] の遅延起動が新プロセスを立てる（この時は文脈は新規）。
    /// 添付コンテキストは送信時に付け直されるので、透過 prompt ではなく表示用の指示文を送る。
    /// 指示が無ければカードを閉じるだけ。
    ///
    /// ACP でログインするエージェント（方式の広告あり）は、外でログインや環境変数を直してから押す想定で、
    /// **プロセスを立て直す**（ログイン待ちのプロセスへ送っても prompt は捨てられ、環境変数も読み直せない）。
    /// 会話は `session/load` で引き継ぐ。
    fn reconnect_after_auth(&mut self, cx: &mut Context<Self>) {
        let active = self.active;
        if let Some(thread) = self
            .threads
            .get_mut(active)
            .filter(|thread| !thread.auth_choices.is_empty())
        {
            thread.command_tx = None;
            thread.session_serial = 0;
        }
        self.dismiss_auth_card(cx);
        self.resend_last_prompt_at(active, cx);
    }

    /// 「再ログインが必要」カードを閉じる（セッションはそのまま＝次の送信が再接続になる）。
    /// ログインの途中なら**やめる**: 送信路を捨ててプロセスごと止める（ブラウザを待ち続けない）。
    fn dismiss_auth_card(&mut self, cx: &mut Context<Self>) {
        if let Some(thread) = self.threads.get_mut(self.active) {
            thread.auth_required = false;
            thread.auth_detail = None;
            thread.auth_resend = false;
            if thread.auth_login.take().is_some() {
                thread.command_tx = None;
                thread.session_serial = 0;
            }
        }
        cx.notify();
    }

    /// カードの方式のボタン: そのセッションでログインを始める。セッションが無ければ立て直す
    /// （開いたら同じ方式の一覧がまた届く）。
    fn start_auth_login(&mut self, choice: acp_client::AuthChoice, cx: &mut Context<Self>) {
        let active = self.active;
        let sent = self.threads.get_mut(active).is_some_and(|thread| {
            let sent = thread.command_tx.as_ref().is_some_and(|command_tx| {
                command_tx
                    .unbounded_send(SessionCommand::Authenticate(choice.id.clone()))
                    .is_ok()
            });
            if sent {
                thread.auth_detail = None;
                thread.auth_login = Some(AuthLogin {
                    method: choice.name.clone(),
                    url: None,
                });
            }
            sent
        });
        if sent {
            cx.notify();
        } else {
            self.reconnect_after_auth(cx);
        }
    }

    /// 最後の発話をそのスレッドへ送り直す。返事が付いていない発話（セッションが開けなかった）は
    /// transcript から外して 1 件に保つ。発話が無ければ何もしない。
    fn resend_last_prompt_at(&mut self, thread_index: usize, cx: &mut Context<Self>) {
        let Some(thread) = self.threads.get_mut(thread_index) else {
            return;
        };
        let last_prompt = thread.entries.iter().rev().find_map(|entry| match entry {
            Entry::User(text) => Some(text.to_string()),
            _ => None,
        });
        if matches!(thread.entries.last(), Some(Entry::User(_))) {
            thread.entries.pop();
        }
        if let Some(prompt) = last_prompt {
            self.send_prompt_entry(thread_index, prompt, None, cx);
        }
    }

    /// このパネルで走っている全スレッドを中断する（編隊セルの「エージェントを止める」・2026-07-27）。
    /// 止めた本数を返す（0 = 走っていなかった）。
    pub fn cancel_all_turns(&mut self, cx: &mut Context<Self>) -> usize {
        let running: Vec<usize> = self
            .threads
            .iter()
            .enumerate()
            .filter(|(_, thread)| thread.running)
            .map(|(index, _)| index)
            .collect();
        for index in &running {
            self.cancel_turn(*index, cx);
        }
        running.len()
    }

    /// このパネルに実行中のスレッドがあるか（編隊セルの片付けメニューが「止める」を出すかの判定）。
    pub fn has_running_thread(&self) -> bool {
        self.threads.iter().any(|thread| thread.running)
    }

    /// セッションのイベントポンプが終わった（＝セッションが終わった）ときの後始末。`serial` が
    /// 今のセッションと違えば古いポンプの残響なので何もしない（畳んだ直後に立て直した
    /// 新セッションを巻き込まない）。送信路を捨て、ターン中なら畳み、切断バナーを立てる。
    fn session_ended(&mut self, thread_id: &str, serial: u64, cx: &mut Context<Self>) {
        let Some(index) = self.thread_index_by_id(thread_id) else {
            return; // スレッドは閉じられた
        };
        let Some(thread) = self.threads.get_mut(index) else {
            return;
        };
        if thread.session_serial != serial {
            return;
        }
        thread.command_tx = None;
        thread.session_lost = true;
        // 待っていたログインはプロセスごと終わった（方式は選び直せる）。
        thread.auth_login = None;
        // 「再開中…」の一言はもう当たらない（切れた印とカードが代わりに出る）。
        thread.session_note = None;
        thread.requeue_pending_steer();
        self.tidy_chat_dir(index);
        // 終端イベント無しでターン中に終わった場合の畳み（running=false なら何もしない）。
        self.abandon_turn(index, &i18n::t!("agent.err_session_ended"), cx);
        self.sync_running_registry(cx);
        cx.notify();
    }

    /// エージェントとの transport が閉じた（SSH 切断・プロセス終了）。送信路を捨て、ターン中なら
    /// 畳み、composer 直上に「切れました」バナー + 再開ボタンを出す。次の送信は自動で
    /// 立ち上げ直す（前回の会話は `session/load` で引き継ぐ）ので、ボタンは「送らずに今すぐ」用。
    fn on_session_lost(&mut self, thread_index: usize, cx: &mut Context<Self>) {
        let Some(thread) = self.threads.get_mut(thread_index) else {
            return;
        };
        thread.command_tx = None;
        thread.session_lost = true;
        thread.session_note = None;
        thread.requeue_pending_steer();
        let message = self.session_lost_reason();
        self.abandon_turn(thread_index, &message, cx);
        self.sync_running_registry(cx);
        cx.notify();
    }

    /// ターンの途中でセッションが切れた時に transcript へ残す 1 行。**手元で動くエージェントには SSH の
    /// 話をしない**（落ちたのはプロセス）。SSH 先で動かしている時だけ SSH の切断の可能性を言う。
    fn session_lost_reason(&self) -> String {
        if self.dest_host.is_remote() {
            i18n::t!("agent.err_session_lost_transport")
        } else {
            i18n::t!("agent.err_session_lost_process")
        }
    }

    /// セッションが切れた印（composer の直上のバナー）の文。SSH の話は SSH 先の時だけ（上と同じ）。
    fn session_lost_banner_text(&self) -> String {
        if self.dest_host.is_remote() {
            i18n::t!("agent.session_lost_banner")
        } else {
            i18n::t!("agent.session_lost_banner_local")
        }
    }

    /// 「再開」ボタン: 送信を待たずにエージェントを立ち上げ直す。前回の会話は `session/load` で
    /// 引き継ぎ、結果（引き継げた/引き継げなかった）は `SessionStarted` で一言出す。
    fn resume_session(&mut self, thread_index: usize, cx: &mut Context<Self>) {
        let Some(cwd) = self.session_cwd(thread_index) else {
            self.fail_turn(thread_index, &i18n::t!("agent.err_no_project"), cx);
            return;
        };
        let already_running = self
            .threads
            .get(thread_index)
            .is_some_and(|thread| thread.command_tx.is_some());
        if already_running {
            return;
        }
        match self.start_session(thread_index, cwd, cx) {
            Ok((command_tx, serial, usage_key)) => {
                if let Some(thread) = self.threads.get_mut(thread_index) {
                    thread.command_tx = Some(command_tx);
                    thread.session_serial = serial;
                    thread.usage_key = Some(usage_key);
                    thread.session_lost = false;
                    thread.session_seated = thread.seat.is_some();
                    thread.session_note =
                        Some(SharedString::from(i18n::t!("agent.session_resuming")));
                }
            }
            Err(message) => self.fail_turn(thread_index, &message, cx),
        }
        cx.notify();
    }

    /// アクティブスレッドの ACP セッションを**送信を待たずに**立てる予約を入れる。
    ///
    /// ACP はセッションが開くまでモデル/権限モードを広告しない。だから「送るまでピルが空で押せない」
    /// を断つには、Zed と同じく**先に繋ぐ**しかない（Zed は `ConversationView` 生成時に
    /// `AgentConnectionStore::request_connection` を呼び、接続が済むまでピル自体を描かない）。
    /// necoder はスレッド 1 本 = プロセス 1 本なので、**人が見ている 1 枚**だけを先張りする。
    ///
    /// 少し遅らせるのは、タブを続けて切り替えた時に通り過ぎたタブの分まで立てないため
    /// （世代番号で最後の予約だけが生き残る）。
    fn schedule_prewarm(&mut self, cx: &mut Context<Self>) {
        let Some(thread_id) = self.prewarm_target(cx) else {
            return;
        };
        self.prewarm_gen = self.prewarm_gen.wrapping_add(1);
        let generation = self.prewarm_gen;
        cx.spawn(async move |panel, cx| {
            cx.background_executor().timer(PREWARM_DELAY).await;
            panel
                .update(cx, |panel, cx| {
                    // 待っている間に別のプロジェクトへ移ったら立てない。
                    if panel.prewarm_gen == generation && panel.prewarm_on_screen {
                        panel.prewarm_thread(&thread_id, cx);
                    }
                })
                .ok();
        })
        .detach();
    }

    /// このパネルを人が見ているか（先張りしてよいパネルか）。
    pub fn is_on_screen(&self) -> bool {
        self.prewarm_on_screen
    }

    /// このパネルを人が見ているかを受け取る。見え始めたら、そこで初めて先張りを予約する。
    /// 立っているセッションは止めない（戻ってすぐ使えるように。回収は idle の弁に任せる）。
    pub fn set_on_screen(&mut self, on_screen: bool, cx: &mut Context<Self>) {
        if self.prewarm_on_screen == on_screen {
            return;
        }
        self.prewarm_on_screen = on_screen;
        if on_screen {
            self.schedule_prewarm(cx);
        }
    }

    /// 先張りの対象（アクティブスレッドの id）。対象が無ければ `None`:
    /// Fleet の Task セル / 見ていないパネル / 宛先未定 / 設定で off / もう繋がっている / この宛先で試行済み。
    fn prewarm_target(&self, cx: &App) -> Option<String> {
        if !self.prewarm_allowed
            || !self.prewarm_on_screen
            || self.dest_cwd.is_none()
            || !settings::get(cx).agent_prewarm
        {
            return None;
        }
        let thread = self.threads.get(self.active)?;
        if thread.command_tx.is_some() || self.prewarmed.contains(&thread.id) {
            return None;
        }
        Some(thread.id.clone())
    }

    /// 予約された先張りを実行する。**静かに**失敗するのが規律 — ユーザーは何も頼んでいないので、
    /// エージェント未導入や起動失敗を transcript のエラーにしない（送信すれば同じ経路で必ず出る）。
    /// 立ったセッションは 1 スレッド 1 回だけ（立った後に落ちても連打しない・composer 直上の「再開」が担当）。
    /// **起こす前に断られた**（使わないにしている・導入されていない等）時は試行の印を残さない — 印が残ると、
    /// 設定でオンにした・入れた後もこのタブは張り直されず、最初に送るまでピル（モデル等）が空のまま
    /// （2026-10-21・更新でエージェントが全部オフに戻り、オンにし直しても一覧が出なかった）。断りは PATH の
    /// 探索までで返る同期の失敗なので、次の契機（設定の変更・タブの切替）で試し直しても重くない。
    fn prewarm_thread(&mut self, thread_id: &str, cx: &mut Context<Self>) {
        let Some(index) = self.thread_index_by_id(thread_id) else {
            return; // 予約から実行までの間に閉じられた
        };
        let Some(cwd) = self.dest_cwd.clone() else {
            return;
        };
        if self
            .threads
            .get(index)
            .is_none_or(|thread| thread.command_tx.is_some())
        {
            return; // もう繋がっている（送信が先に立てた等）
        }
        // 初回に binary を落とすエージェント（H2-b）は先張りしない。見ただけのタブで数十〜数百 MB を
        // 黙って落とさない（最初の送信で、落としていることを出してから落とす）。
        if self.needs_binary_deploy(index, cx) {
            return;
        }
        if !self.prewarmed.insert(thread_id.to_string()) {
            return;
        }
        let Ok((command_tx, serial, usage_key)) = self.start_session(index, cwd, cx) else {
            // 使わないにしている・導入されていない。ここでは黙り、オンにした後に張り直せるよう印を外す。
            self.prewarmed.remove(thread_id);
            return;
        };
        if let Some(thread) = self.threads.get_mut(index) {
            thread.command_tx = Some(command_tx);
            thread.session_serial = serial;
            thread.usage_key = Some(usage_key);
            thread.session_lost = false;
            thread.session_used = false;
            thread.session_seated = thread.seat.is_some();
        }
        self.prewarm_order.retain(|id| id != thread_id);
        self.prewarm_order.push(thread_id.to_string());
        self.retire_idle_prewarms();
        cx.notify();
    }

    /// 開発用（`NECODER_AGENT_START_PROBE`）: いまのスレッドを `agent` にしてセッションだけを立てる
    /// （プロンプトは送らない）。起動できなければ「再開」と同じく失敗の 1 行を出す。
    #[cfg(debug_assertions)]
    fn debug_start_session(&mut self, agent: &str, cx: &mut Context<Self>) {
        let index = self.active;
        let Some(thread) = self.threads.get_mut(index) else {
            return;
        };
        thread.agent = SharedString::from(agent.to_string());
        apply_agent_sticky(thread, cx);
        let Some(cwd) = self.session_cwd(index) else {
            self.fail_turn(index, &i18n::t!("agent.err_no_project"), cx);
            return;
        };
        match self.start_session(index, cwd, cx) {
            Ok((command_tx, serial, usage_key)) => {
                if let Some(thread) = self.threads.get_mut(index) {
                    thread.command_tx = Some(command_tx);
                    thread.session_serial = serial;
                    thread.usage_key = Some(usage_key);
                    thread.session_lost = false;
                }
            }
            Err(message) => self.fail_turn(index, &message, cx),
        }
        cx.notify();
    }

    /// このスレッドのエージェントが、起こす前に binary を落として置く必要があるか（レジストリから
    /// 足した binary で、この版をまだ置いていない・手元だけ）。組み込みはレジストリを読まずに `false`。
    fn needs_binary_deploy(&self, thread_index: usize, cx: &App) -> bool {
        let Some(agent) = self
            .threads
            .get(thread_index)
            .and_then(|thread| settings::agent_by_label(cx, &thread.agent))
        else {
            return false;
        };
        let from_registry = agent.custom().is_some_and(|custom| {
            matches!(custom.launch, acp_client::CustomLaunch::Registry { .. })
        });
        from_registry
            && agent.needs_deploy(
                self.dest_host.as_ref(),
                acp_client::registry::load_cached().as_ref(),
            )
    }

    /// 先張りしたまま **1 度も使っていない** セッションが [`MAX_IDLE_PREWARMED_SESSIONS`] を
    /// 超えたら、古い方から畳む（見るだけ見たタブの分までエージェントを常駐させない）。
    ///
    /// 畳むのは送信路を捨てるだけ（`run_session` が抜け、`HostProcess` の drop でプロセスも落ちる）。
    /// `session_serial` を 0 に戻すのが要点で、これでポンプ終了の後始末（[`Self::session_ended`]）が
    /// 「今のセッションではない」と判断して**切断バナーを出さない**（意図して畳んだので当然）。
    /// エージェント側の session id は残すので、次に先張りした時は `session/load` で続きに戻れる。
    fn retire_idle_prewarms(&mut self) {
        while self.prewarm_order.len() > MAX_IDLE_PREWARMED_SESSIONS {
            let oldest = self.prewarm_order.remove(0);
            let Some(index) = self.thread_index_by_id(&oldest) else {
                continue; // 閉じられたタブ
            };
            let Some(thread) = self.threads.get_mut(index) else {
                continue;
            };
            // 使われたセッション（送信済み・実行中・承認待ち）は畳まない。
            if thread.session_used
                || thread.running
                || thread.pending_permission.is_some()
                || thread.pending_elicitation.is_some()
            {
                continue;
            }
            thread.command_tx = None;
            thread.session_serial = 0;
            self.prewarmed.remove(&oldest); // 戻ってきたらまた張れる
        }
    }

    /// スレッドの ACP セッション id を DB に書く（`SessionStarted` のたび）。再起動後の復元で
    /// 読み戻し、エージェントの立ち上げ直しで会話を引き継ぐ鍵になる。
    fn persist_session_id(&self, thread_index: usize) {
        let (Some(storage), Some(thread)) = (self.storage.as_ref(), self.threads.get(thread_index))
        else {
            return;
        };
        let Some(session_id) = thread.acp_session_id.as_deref() else {
            return;
        };
        if let Err(error) = storage.set_thread_session(&thread.id, session_id) {
            eprintln!("ACP セッション id の永続化に失敗: {error:#}");
        }
    }

    /// 終端イベントが期待できないターンを**ローカルで**畳む（セッション断・強制中断の後始末）。
    /// `running` を落として「中断で終わった」ラッチを立て、送信路も捨てる（次の送信で貼り直す）。
    fn abandon_turn(&mut self, thread_index: usize, message: &str, cx: &mut Context<Self>) {
        let abandoned = if let Some(thread) = self.threads.get_mut(thread_index) {
            if !thread.running {
                return; // 既に畳まれている（終端イベントが先に来た等）
            }
            thread.running = false;
            thread.drop_held_prompt();
            thread.pending_permission = None;
            thread.command_tx = None; // 死んだ送信路は捨てる（次の prompt で再起動）
            thread.done = Some(TurnEnd::Interrupted);
            thread.done_at = Some(std::time::Instant::now());
            thread.digest = digest_tail(message).or(thread.digest.take());
            thread
                .entries
                .push(Entry::Agent(SharedString::from(message.to_string())));
            Some((
                thread.name.clone(),
                SharedString::from(thread.id.clone()),
                thread.color,
                thread.muted,
            ))
        } else {
            None
        };
        if let Some((thread, thread_id, color, muted)) = abandoned {
            cx.emit(PanelEvent::TurnFailed {
                thread,
                thread_id,
                color,
                message: SharedString::from(message.to_string()),
                muted,
            });
        }
        self.sync_running_registry(cx);
        cx.notify();
    }

    /// レイアウト済みの「ビューポート先頭の項目 index」。`scroll_to_end` / `reset` の直後は
    /// `logical_scroll_top` が**末尾の番兵値（= 項目数）**になり、次の prepaint で実値へ置き換わる。
    /// 番兵をそのまま読むと「直近の問いは上に隠れた」と 1 フレームだけ誤判定し、固定プロンプトが
    /// 出没して transcript 全体が上下に揺れる（2026-09-17）。番兵の間は直前の実値を返す。
    fn transcript_top_item(&self) -> usize {
        let top_item = self.transcript_list.logical_scroll_top().item_ix;
        if top_item < self.transcript_list.item_count() {
            self.transcript_top_item_seen.set(top_item);
        }
        self.transcript_top_item_seen.get()
    }

    /// [`Self::transcript_top_item`] に、その項目の上端がどれだけ欠けているかを添えたもの。
    /// 番兵の間は直前の項目の上端（欠けなし）として扱う。
    fn transcript_top_offset(&self) -> ListOffset {
        let top = self.transcript_list.logical_scroll_top();
        if top.item_ix < self.transcript_list.item_count() {
            self.transcript_top_item_seen.set(top.item_ix);
            return top;
        }
        ListOffset {
            item_ix: self.transcript_top_item_seen.get(),
            offset_in_item: px(0.),
        }
    }

    /// `logical_scroll_top` が番兵値のまま（= まだレイアウトされていない）か。
    ///
    /// 項目が 0 の時は決める先頭が無いので待たない。gpui は 0 項目の一覧に `item_ix = 0` を返し続ける
    /// ので、`0 >= 0` で「未確定」と読むと、空のスレッドを開いている間ずっと毎フレーム描き直す
    /// （初回起動の Windows でアイドル中に 1 コアの約 9 割を使っていた・#69）。
    fn transcript_top_item_pending(&self) -> bool {
        let item_count = self.transcript_list.item_count();
        item_count > 0 && self.transcript_list.logical_scroll_top().item_ix >= item_count
    }

    /// transcript の仮想リスト項目数。Entry に加え、送信直後など本文がまだ無い間だけ
    /// generating 行を末尾の仮想項目として数える。スレッドが無い空状態も 1 項目で描く。
    fn transcript_item_count(&self) -> usize {
        let Some(thread) = self.threads.get(self.active) else {
            return 1;
        };
        let tail_is_streaming = thread
            .entries
            .last()
            .is_some_and(|entry| matches!(entry, Entry::Agent(_) | Entry::Thinking(_)));
        thread.entries.len() + usize::from(thread.running && !tail_is_streaming)
    }

    fn reset_transcript_list(&self, scroll_to_end: bool) {
        self.transcript_list.reset(self.transcript_item_count());
        self.transcript_top_item_seen.set(0); // 別スレッドの先頭位置を持ち越さない
        if scroll_to_end {
            self.transcript_list.scroll_to_end();
        }
    }

    /// 現在見えている位置から、ひとつ前のユーザー指示をビューポート先頭へ揃える。
    /// ボタンを繰り返し押せば、指示単位で会話を遡れる。
    fn jump_to_previous_user_entry(&mut self, cx: &mut Context<Self>) {
        let top_item = self.transcript_list.logical_scroll_top().item_ix;
        let target = self
            .threads
            .get(self.active)
            .and_then(|thread| previous_user_entry_index(&thread.entries, top_item));
        if let Some(index) = target {
            self.transcript_list.scroll_to(ListOffset {
                item_ix: index,
                offset_in_item: px(0.),
            });
        }
        // scroll_to_top_of_item は prepaint で反映されるため、次の描画でボタンの遡り先も更新する。
        cx.notify();
    }

    fn switch_thread(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.threads.len() || index == self.active {
            return;
        }
        self.save_active_draft(cx);
        self.renaming = None; // 別タブへ切替えたら編集中の改名は破棄する
        self.active = index;
        self.reset_transcript_list(true); // 切替先は最新（末尾）を見せる
        self.refresh_transcript_search(cx); // 別の会話を開いた＝一致も数え直す
        let color = self.active_color();
        let draft = self.threads[index].draft.clone();
        self.composer.update(cx, |composer, cx| {
            composer.set_plain_text(&draft, cx);
            composer.set_accent(color, cx);
        });
        // 切替先が idle で送信待ちを持っていれば流す（裏で完了したスレッドのキューをここで消化）。
        self.flush_queued_prompt(cx);
        // 見ているタブのセッションを先に張る（ピルを空で放置しない）。
        self.schedule_prewarm(cx);
        cx.notify();
    }

    /// スレッドタブを閉じる（× ボタン / ⌘W）。**最後の 1 枚も閉じられる**（空状態＝＋で再開）。
    /// ACP セッション（`command_tx`）は畳むが、会話履歴ごと closed_threads に退避し ⌘⇧T で復元可能。
    fn remove_thread(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.threads.len() {
            return;
        }
        // 閉じる＝一覧から消える。台帳（threads.archived）も落とさないと、次回起動の復元
        // （`load_threads` は archived = 0 を全部開く）で閉じたはずのタブが戻る。
        // × と ⌘W はここを通るだけで `close_thread` を経由していなかった（2026-09-11）。
        if let (Some(storage), Some(thread)) = (self.storage.clone(), self.threads.get(index)) {
            if let Err(error) = storage.archive_thread(&thread.id) {
                eprintln!("スレッドのアーカイブに失敗（次回起動で復活する）: {error:#}");
            }
        }
        self.save_active_draft(cx);
        let mut closed = self.threads.remove(index);
        closed.command_tx = None; // セッションは畳む（復元時に次の送信で張り直す）
        closed.running = false;
        closed.drop_held_prompt();
        closed.turn_started_at = None;
        closed.pending_permission = None;
        closed.pending_elicitation = None;
        closed.session_serial = 0;
        // `!` で走らせているコマンドも止める（閉じたタブの裏で動かし続けない）。
        self.stop_shell_runs_of(&mut closed, cx);
        self.closed_threads.push(ClosedThread::new(closed));
        self.release_transcript_caches();
        self.sync_running_registry(cx);
        self.reset_transcript_list(true);
        // active を有効域へ寄せる。空になったら 0（描画は get(active)=None で空状態になる）。
        if self.threads.is_empty() {
            self.active = 0;
        } else if index < self.active {
            self.active -= 1;
        } else if index == self.active {
            self.active = self.active.min(self.threads.len() - 1);
        }
        let color = self.active_color();
        let draft = self
            .threads
            .get(self.active)
            .map(|thread| thread.draft.clone())
            .unwrap_or_default();
        self.composer.update(cx, |composer, cx| {
            composer.set_plain_text(&draft, cx);
            composer.set_accent(color, cx);
        });
        cx.notify();
    }

    /// 指定インデックスのスレッドを閉じる（アーカイブして一覧から除く）。編隊セルの × / herd 行の削除・
    /// ⌘W から共用。台帳の行は残り、`closed_threads` に積むので ⌘⇧T で復元できる（M12-1）。
    /// 閉じる経路は 1 本（[`Self::remove_thread`]）＝タブの × と挙動を違えない。
    pub fn close_thread(&mut self, index: usize, cx: &mut Context<Self>) {
        self.remove_thread(index, cx);
    }

    /// アクティブな AI スレッドタブを閉じる（⌘W）。workspace が Agent フォーカス時に呼ぶ。
    pub fn close_active_thread(&mut self, cx: &mut Context<Self>) {
        self.close_thread(self.active, cx);
    }

    /// 直近に閉じたスレッドを復元する（⌘⇧T。会話履歴ごと戻し、末尾へ追加してアクティブに）。
    pub fn restore_closed_thread(&mut self, cx: &mut Context<Self>) {
        if let Some(mut closed) = self.closed_threads.pop() {
            if let Err(error) = closed.restore_entries() {
                eprintln!("閉じたスレッドの復元に失敗（再試行可能）: {error:#}");
                self.closed_threads.push(closed);
                return;
            }
            let thread = closed.thread;
            self.save_active_draft(cx);
            self.unarchive(&thread.id);
            self.threads.push(thread);
            self.active = self.threads.len() - 1;
            self.reset_transcript_list(true);
            let color = self.active_color();
            let draft = self.threads[self.active].draft.clone();
            self.composer.update(cx, |composer, cx| {
                composer.set_plain_text(&draft, cx);
                composer.set_accent(color, cx);
            });
            cx.notify();
        }
    }

    /// 開き直したスレッドを一覧へ戻す（台帳のアーカイブ印を外す）。外し忘れると、開いたタブが
    /// 次回起動の復元から漏れて黙って消える。
    fn unarchive(&self, thread_id: &str) {
        if let Some(storage) = self.storage.as_ref() {
            if let Err(error) = storage.unarchive_thread(thread_id) {
                eprintln!("スレッドのアーカイブ解除に失敗（次回起動で消える）: {error:#}");
            }
        }
    }

    /// 履歴から選んだスレッドを開く（#5）。既に開いていれば切替、無ければ復元して末尾へ・アクティブに。
    /// 開いたスレッドの index を返す（編隊モードが復元セルを出すのに使う・M14。storage 無しは None）。
    pub fn open_thread_from_history(
        &mut self,
        id: &str,
        name: &str,
        color_index: usize,
        created_at_ms: i64,
        last_input_at_ms: Option<i64>,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        self.open_stored_thread(
            id,
            name,
            color_index,
            created_at_ms,
            last_input_at_ms,
            RESTORED_TURNS,
            cx,
        )
    }

    /// [`Self::open_thread_from_history`] の本体。`turn_limit` = 復元する直近の turn の数。
    #[allow(clippy::too_many_arguments)]
    fn open_stored_thread(
        &mut self,
        id: &str,
        name: &str,
        color_index: usize,
        created_at_ms: i64,
        last_input_at_ms: Option<i64>,
        turn_limit: i64,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        if let Some(index) = self.threads.iter().position(|thread| thread.id == id) {
            self.switch_thread(index, cx);
            return Some(index);
        }
        let storage = self.storage.clone()?;
        self.save_active_draft(cx);
        self.unarchive(id);
        let mut thread = thread_from_storage(&storage, id, name, color_index, turn_limit, cx);
        thread.created_at_ms = created_at_ms;
        thread.last_input_at_ms = last_input_at_ms;
        self.threads.push(thread);
        self.active = self.threads.len() - 1;
        self.renaming = None;
        let color = self.active_color();
        self.composer.update(cx, |composer, cx| {
            composer.set_plain_text("", cx);
            composer.set_accent(color, cx);
        });
        self.reset_transcript_list(true);
        cx.notify();
        Some(self.active)
    }

    /// composer（入力欄）にキーボードフォーカスを移す。タブ操作時に呼び「Agent にいる」状態にする。
    pub fn focus_composer(&self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.composer.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    /// パネル内のいずれかの面（composer / transcript / ＋context / 改名モーダル）にフォーカスがあるか。
    /// プロジェクト切替が「Agent に居た」ことを覚え、切替先の composer へフォーカスを追従させるのに使う
    /// （旧 session のパネルは切替でツリーから外れ、フォーカスが迷子になると全キーが死ぬため）。
    pub fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.composer
            .read(cx)
            .focus_handle(cx)
            .contains_focused(window, cx)
            || self.transcript_focus.contains_focused(window, cx)
            || self
                .context_focus
                .as_ref()
                .is_some_and(|focus| focus.contains_focused(window, cx))
            || self.renaming.as_ref().is_some_and(|(_, editor)| {
                editor
                    .read(cx)
                    .focus_handle(cx)
                    .contains_focused(window, cx)
            })
            || self.elicitation_input_focused(window, cx)
    }

    fn save_active_draft(&mut self, cx: &App) {
        if let Some(thread) = self.threads.get_mut(self.active) {
            thread.draft = self.composer.read(cx).plain_text();
        }
    }

    /// 次のタブへ（Chrome ⌘⌥→ / ⌃Tab。末尾で先頭へ回る）。
    pub fn select_next_thread(&mut self, cx: &mut Context<Self>) {
        if self.threads.len() > 1 {
            self.switch_thread((self.active + 1) % self.threads.len(), cx);
        }
    }

    /// 前のタブへ（Chrome ⌘⌥← / ⌃⇧Tab。先頭で末尾へ回る）。
    pub fn select_prev_thread(&mut self, cx: &mut Context<Self>) {
        let count = self.threads.len();
        if count > 1 {
            self.switch_thread((self.active + count - 1) % count, cx);
        }
    }

    /// タブを `from` から `to` へ移動する（ドラッグ並べ替え）。active は同じスレッドを指し続ける。
    fn move_thread(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        let count = self.threads.len();
        if from >= count || to >= count || from == to {
            return;
        }
        let thread = self.threads.remove(from);
        self.threads.insert(to, thread);
        // active が指すスレッドを追従させる（remove→insert のインデックスずれを補正）。
        self.active = if self.active == from {
            to
        } else {
            let mut active = self.active;
            if from < active {
                active -= 1;
            }
            if to <= active {
                active += 1;
            }
            active
        };
        cx.notify();
    }

    fn add_thread(&mut self, cx: &mut Context<Self>) {
        let index = self.threads.len();
        let mut thread = Thread::empty(default_thread_name(index), index);
        // 既定エージェント + 前回のモデル/思考量（§8 の sticky）で開く。
        apply_thread_defaults(&mut thread, cx);
        // 権限モードは agent 広告依存で settings に sticky を持たないため、直前まで見ていたタブから
        // 引き継ぐ（「タブを開くたびに mode が default に戻る」を断つ）。
        if let Some(previous) = self.threads.get(self.active) {
            thread.permission_mode = previous.permission_mode.clone();
            // モデル/思考量も、sticky が空（一度もピルで選んでいない）なら直前タブが**実際に使って
            // いる**値を引き継ぐ。同じ agent のときだけ＝別 vendor の綴りは持ち込まない。
            if previous.agent == thread.agent {
                if thread.model.is_empty() {
                    thread.model = previous.model.clone();
                }
                if thread.effort.is_empty() {
                    thread.effort = previous.effort.clone();
                }
            }
        }
        self.threads.push(thread);
        self.switch_thread(index, cx);
        self.schedule_prewarm(cx);
        cx.notify();
    }

    /// スレッド名のモーダル編集を開始する（ダブルクリック・#4）。IME 正しい `EditorView::plain` を使う。
    fn start_rename(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.threads.len() {
            return;
        }
        if self
            .renaming
            .as_ref()
            .is_some_and(|(editing, _)| *editing == index)
        {
            return; // 既に同じタブを編集中
        }
        let color = self.threads[index].color;
        let name = self.threads[index].name.clone();
        // Enter で確定（submit_on_enter=true・IME 変換確定の Enter では Submit を出さない＝誤確定しない）。
        let editor = cx.new(|cx| {
            let mut view = EditorView::plain(self.theme.clone(), color, true, cx);
            view.set_plain_text(name.as_ref(), cx);
            view
        });
        cx.subscribe(&editor, |panel, _editor, event, cx| match event {
            ComposerEvent::Submit => panel.confirm_rename(cx),
            // 改名入力は固定高（1 行）なので高さ追従は不要。
            ComposerEvent::ContentHeightChanged => {}
        })
        .detach();
        let handle = editor.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        self.renaming = Some((index, editor));
        cx.notify();
    }

    /// 改名を確定する（Enter）。空白のみは無視。手動改名フラグを立て永続化する（#4）。
    fn confirm_rename(&mut self, cx: &mut Context<Self>) {
        let Some((index, editor)) = self.renaming.take() else {
            return;
        };
        let text = editor.read(cx).plain_text();
        // `:rocket:` は絵文字に（O20・A08・Task 名と同じ）。
        let name = ui::emoji::expand_shortcodes(text.trim());
        if !name.is_empty() {
            let mut unseated = None;
            if let Some(thread) = self.threads.get_mut(index) {
                thread.name = SharedString::from(name);
                thread.name_is_custom = true; // 以後 AI 自動命名で上書きしない
                                              // 席は名前ではなく席に付く（FLEET-V2 §5.8-5）。改名 = 席から降りる（前置きも外す）。
                if thread.seat.take().is_some() {
                    unseated = Some(thread.id.clone());
                }
            }
            if let Some(id) = unseated {
                self.prompt_context.remove(&id);
            }
            // 名前（メタ）だけ保存する。生成中に改名しても、途中の本文を DB に書かない。
            self.persist_thread_meta(index);
            self.persist_custom_name(index);
        }
        cx.notify();
    }

    /// 「人が名前を付けた」印を DB に残す（再起動後もエージェントの会話名で上書きしない・O2）。
    fn persist_custom_name(&self, thread_index: usize) {
        let (Some(storage), Some(thread)) = (self.storage.as_ref(), self.threads.get(thread_index))
        else {
            return;
        };
        if let Err(error) = storage.set_thread_name_custom(&thread.id, true) {
            eprintln!(
                "スレッド名の手動の印を保存できない（再起動後に会話名で上書きされうる）: {error:#}"
            );
        }
    }

    /// 改名を取り消す（Esc / 別タブへ切替）。入力内容は破棄する。
    fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        if self.renaming.take().is_some() {
            cx.notify();
        }
    }

    /// スレッド名変更モーダル。狭いタブ内へ EditorView を埋めると入力欄がクリップされ、
    /// IME の変換中かどうかも判別できなかったため、入力・説明・確定操作を独立した面にまとめる。
    fn render_rename_dialog(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (index, editor) = self.renaming.as_ref()?;
        let thread = self.threads.get(*index)?;
        let theme = self.theme.clone();
        let color = thread.color;

        let button = |id: &'static str, label: SharedString, primary: bool| {
            div()
                .id(id)
                .px(px(13.))
                .py(px(5.))
                .rounded(px(6.))
                .border_1()
                .border_color(if primary { color } else { theme.border })
                .bg(if primary {
                    color.alpha(0.16)
                } else {
                    theme.bg1
                })
                .text_size(px(12.))
                .text_color(if primary { color } else { theme.fg1 })
                .cursor_pointer()
                .hover(|style| style.bg(theme.bg3))
                .child(label)
        };

        let card = div()
            .w(px(300.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(16.))
            .rounded(px(10.))
            .bg(theme.bg2)
            .border_1()
            .border_color(theme.border)
            .shadow(vec![gpui::BoxShadow::new(
                px(0.),
                px(12.),
                gpui::hsla(0., 0., 0., 0.5),
            )
            .blur_radius(px(28.))])
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                if event.keystroke.key.as_str() == "escape" {
                    this.cancel_rename(cx);
                    // 親（パネル root）の Esc へ渡さない＝改名を閉じたついでに走行中のターンを
                    // 中断しない。
                    cx.stop_propagation();
                }
            }))
            // カード内の操作を背面のキャンセル面・composer フォーカスへ伝えない。
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _window, cx| cx.stop_propagation()),
            )
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg0)
                    .child(SharedString::from(i18n::t!("agent.rename_thread_title"))),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.fg2)
                    .child(SharedString::from(i18n::t!("agent.rename_thread_label"))),
            )
            .child(
                div()
                    .w_full()
                    .h(px(34.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(color)
                    .bg(theme.bg0)
                    .overflow_hidden()
                    .child(editor.clone()),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(theme.fg2)
                    .child(SharedString::from(i18n::t!("agent.rename_thread_hint"))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        button(
                            "rename-thread-cancel",
                            SharedString::from(i18n::t!("agent.rename_thread_cancel")),
                            false,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _window, cx| this.cancel_rename(cx)),
                        ),
                    )
                    .child(
                        button(
                            "rename-thread-confirm",
                            SharedString::from(i18n::t!("agent.rename_thread_confirm")),
                            true,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _window, cx| this.confirm_rename(cx)),
                        ),
                    ),
            );

        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::hsla(0., 0., 0., 0.45))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _window, cx| this.cancel_rename(cx)),
                )
                .child(card)
                .into_any_element(),
        )
    }

    /// 開発用: いまのスレッドにレート制限の知らせを流す（`NECODER_USAGE_PROBE`・O11 の offscreen 検証）。
    /// 本番と同じ `on_event` を通す（置き場への反映・statusbar の再描画まで）。`near` = 上限に近い値 /
    /// `blocked` = 上限に達して止められた値 / それ以外 = ふだんの値。
    #[cfg(debug_assertions)]
    pub fn debug_seed_rate_limits(&mut self, variant: &str, cx: &mut Context<Self>) {
        use acp_client::usage::{LimitStatus, LimitWindow, RateLimits, WindowUsage};
        let now_secs = now_unix_ms() / 1000;
        let (status, five_hour, weekly, opus) = match variant {
            "near" => (LimitStatus::Warning, 86.0, 41.0, 83.0),
            "blocked" => (LimitStatus::Rejected, 100.0, 64.0, 70.0),
            _ => (LimitStatus::Allowed, 42.0, 18.0, 12.0),
        };
        let window = |window: LimitWindow, percent: f64, seconds: i64| WindowUsage {
            window,
            used_percent: Some(percent),
            resets_at: Some(now_secs + seconds),
        };
        let active = self.active;
        self.on_event(
            active,
            AgentEvent::RateLimits(RateLimits {
                status: Some(status),
                windows: vec![
                    window(LimitWindow::FiveHour, five_hour, 2 * 3_600 + 13 * 60),
                    window(LimitWindow::Weekly, weekly, 4 * 86_400 + 3 * 3_600),
                    window(
                        LimitWindow::Named("seven_day_opus".into()),
                        opus,
                        4 * 86_400 + 3 * 3_600,
                    ),
                ],
            }),
            cx,
        );
    }

    /// 開発用: composer の `/` 補完を開いた状態にする（`NECODER_SLASH_PROBE`・O2 の offscreen 検証）。
    /// `text` を composer に入れてフォーカスする。`fake` なら偽のコマンド一覧を先に流し込む
    /// （実エージェント無しで描画を確かめる。偽でなければ先張りしたセッションの本物の一覧を使う）。
    #[cfg(debug_assertions)]
    pub fn debug_slash_probe(
        &mut self,
        text: &str,
        fake: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if fake {
            let command =
                |name: &str, description: &str, hint: Option<&str>| acp_client::SlashCommand {
                    name: name.to_string(),
                    description: description.to_string(),
                    hint: hint.map(str::to_string),
                };
            let commands = vec![
                command(
                    "compact",
                    "Clear conversation history but keep a summary in context",
                    Some("<optional custom summarization instructions>"),
                ),
                command("context", "Visualize current context usage", None),
                command("cost", "Show the total cost and duration", None),
                command(
                    "review",
                    "Review a pull request",
                    Some("optional review instructions"),
                ),
                command(
                    "mcp:github:pr",
                    "Create a pull request from the current branch (MCP)",
                    Some("title"),
                ),
                command("init", "Initialize a new CLAUDE.md file", None),
            ];
            let active = self.active;
            self.on_event(active, AgentEvent::Commands(commands), cx);
        }
        self.composer
            .update(cx, |composer, cx| composer.set_plain_text(text, cx));
        self.focus_composer(window, cx);
        cx.notify();
    }

    /// 開発用: フォーカス無しで改名モーダルを開く（offscreen スクショ検証・#4）。
    #[cfg(debug_assertions)]
    pub fn debug_start_rename(&mut self, cx: &mut Context<Self>) {
        let index = self.active;
        if index >= self.threads.len() {
            return;
        }
        let color = self.threads[index].color;
        let name = self.threads[index].name.clone();
        let editor = cx.new(|cx| {
            let mut view = EditorView::plain(self.theme.clone(), color, true, cx);
            view.set_plain_text(name.as_ref(), cx);
            view
        });
        self.renaming = Some((index, editor));
        cx.notify();
    }

    /// 開発用: 複数スレッドに各状態（Working/Blocked/Done/中断 Done）を仕込む（offscreen で
    /// タブ・List・beacon・フッター・レール・⌘O の状態表示を1枚で検証する・#）。
    #[cfg(debug_assertions)]
    /// 開発用: 管制タブの受入シナリオ（P3・`NECODER_CONTROL_PROBE`）。Task パネル（1 thread）へ
    /// Working/Blocked/Done/Failed/Idle の代表状態を digest 素材つきで仕込む。
    #[cfg(debug_assertions)]
    pub fn debug_set_state(&mut self, style: u8, cx: &mut Context<Self>) {
        use std::time::{Duration, Instant};
        let Some(thread) = self.threads.get_mut(0) else {
            return;
        };
        match style {
            0 => {
                // Working: ライブ digest（実行中ツール + plan 進行中）・経過 12 分。
                thread.running = true;
                thread.turn_started_at = Instant::now().checked_sub(Duration::from_secs(12 * 60));
                thread.tokens_used = 42_100;
                thread.tokens_shown = 42_100.0;
                thread.entries.push(Entry::Step {
                    id: None,
                    tool: "Bash(cargo test -p necoder)".into(),
                    args: SharedString::default(),
                    result: None,
                    result_lines: 0,
                    diffs: Vec::new(),
                    parent: None,
                });
                thread.plan = vec![
                    PlanItem {
                        content: "設計を確認".into(),
                        status: PlanStatus::Completed,
                    },
                    PlanItem {
                        content: "実装".into(),
                        status: PlanStatus::Completed,
                    },
                    PlanItem {
                        content: "テスト修正".into(),
                        status: PlanStatus::InProgress,
                    },
                    PlanItem {
                        content: "docs 更新".into(),
                        status: PlanStatus::Pending,
                    },
                    PlanItem {
                        content: "スクショ検証".into(),
                        status: PlanStatus::Pending,
                    },
                ];
            }
            1 => {
                // Blocked: 45 秒待ちの承認カード（respond は宙ぶらりんで良い＝描画検証専用）。
                let (respond, _rx) = mpsc::unbounded();
                let title = SharedString::from("shell: cargo publish を実行してよいですか");
                thread.digest = Some(title.clone());
                thread.running = true;
                thread.turn_started_at = Instant::now().checked_sub(Duration::from_secs(70));
                thread.tokens_used = 8_400;
                thread.tokens_shown = 8_400.0;
                thread.pending_permission = Some(PendingPermission {
                    remote_id: new_thread_id(),
                    title,
                    diffs: Vec::new(),
                    // Diff 無しツールの実引数表示（tool poisoning 対策）を描画検証で写すためのデモ値。
                    raw_input: Some(SharedString::from(
                        "{\n  \"command\": \"cargo publish\",\n  \"cwd\": \"/Users/daichi/Work/experience/necoder\"\n}",
                    )),
                    options: vec![
                        PermissionChoice {
                            label: "許可".into(),
                            kind: PermissionKind::Allow,
                        },
                        PermissionChoice {
                            label: "常に許可".into(),
                            kind: PermissionKind::AllowAlways,
                        },
                        PermissionChoice {
                            label: "拒否".into(),
                            kind: PermissionKind::Reject,
                        },
                    ],
                    respond,
                    since: Instant::now()
                        .checked_sub(Duration::from_secs(45))
                        .unwrap_or_else(Instant::now),
                    chat_grantable: Vec::new(),
                });
            }
            2 => {
                thread.done = Some(TurnEnd::Completed);
                thread.digest =
                    Some("ヒーロー節を ja/en 両方書き換え、スクショ検証まで完了。".into());
                thread.tier2 = Some("LP のヒーロー節を ja/en 両方更新し radar clean".into());
                thread.tokens_used = 12_000;
                thread.tokens_shown = 12_000.0;
            }
            3 => {
                thread.done = Some(TurnEnd::Interrupted);
                thread.digest = Some("cargo check 失敗 (2) — notify 8.2 の API 変更".into());
                thread.tier2 = Some("notify 8.2 の破壊的変更で cargo check が 2 件失敗".into());
                thread.tokens_used = 5_100;
                thread.tokens_shown = 5_100.0;
            }
            _ => {}
        }
        self.sync_running_registry(cx);
        cx.notify();
    }

    /// 開発用: アクティブスレッドへ選択肢付きの質問を 1 つ届ける（O12: 質問待ちの通知・要対応・
    /// トーストの撮影・workspace のテスト）。実際の `ElicitationRequest` と同じ `on_event` を通す。
    /// 答えはどこにも返らない。
    pub fn debug_ask_question(&mut self, cx: &mut Context<Self>) {
        let (respond, _answers) = mpsc::unbounded();
        let choice = |title: &str| acp_client::ElicitationChoice {
            value: title.to_string(),
            title: title.to_string(),
            description: None,
        };
        let field = acp_client::ElicitationField {
            name: "question_0".to_string(),
            label: "方針".to_string(),
            options: vec![choice("ropey で進める"), choice("sum-tree で進める")],
            multi: false,
            custom_answer: Some("question_0_custom".to_string()),
        };
        self.on_event(
            self.active,
            AgentEvent::ElicitationRequest {
                message: "バッファはどちらで実装しますか？".to_string(),
                fields: vec![field],
                respond,
            },
            cx,
        );
    }

    /// 開発用: アクティブスレッドへ「許可 / 拒否」の承認要求を 1 つ届ける（workspace のテスト・Captain の
    /// 推薦が今の要求にだけ付くことの確認）。実際の `PermissionRequest` と同じ `on_event` を通すので、
    /// Blocked への遷移と `PanelEvent::PermissionWaiting` まで本物の経路で起きる。返すのは選ばれた添字の受け口。
    pub fn debug_request_permission(
        &mut self,
        title: &str,
        cx: &mut Context<Self>,
    ) -> mpsc::UnboundedReceiver<usize> {
        let (respond, answers) = mpsc::unbounded();
        self.on_event(
            self.active,
            AgentEvent::PermissionRequest {
                title: title.to_string(),
                kind: Some(acp_client::ToolCallKind::Execute),
                paths: Vec::new(),
                diffs: Vec::new(),
                raw_input: None,
                options: vec![
                    PermissionChoice {
                        label: "許可".into(),
                        kind: PermissionKind::Allow,
                    },
                    PermissionChoice {
                        label: "拒否".into(),
                        kind: PermissionKind::Reject,
                    },
                ],
                tool_call_id: String::new(),
                mcp_tool: false,
                respond,
            },
            cx,
        );
        answers
    }

    /// 開発用: アクティブスレッドのエージェントから、ターンの外で続いている仕事の知らせが届いたことにする
    /// （workspace の終了の確認のテスト）。実際の `BackgroundWork` と同じ `on_event` を通す。エージェントは
    /// 起こさず、動いている印として、受け手のいない送信路だけを持たせる。
    pub fn debug_report_background_work(
        &mut self,
        running: bool,
        tasks: usize,
        cx: &mut Context<Self>,
    ) {
        if let Some(thread) = self.threads.get_mut(self.active) {
            thread.command_tx.get_or_insert_with(|| mpsc::unbounded().0);
        }
        self.on_event(
            self.active,
            AgentEvent::BackgroundWork(acp_client::background::BackgroundWork {
                running,
                tasks,
                wakeups: Vec::new(),
            }),
            cx,
        );
    }

    pub fn debug_set_activities(&mut self, cx: &mut Context<Self>) {
        for (index, thread) in self.threads.iter_mut().enumerate() {
            thread.running = false;
            thread.done = None;
            thread.pending_permission = None;
            match index % 4 {
                0 => {
                    // Working: digest はライブ素材（最新ツール + plan の進行中）から合成される（P1）。
                    thread.running = true;
                    thread.turn_started_at = Some(std::time::Instant::now());
                    thread.entries.push(Entry::Step {
                        id: None,
                        tool: "Bash cargo test -p necoder".into(),
                        args: SharedString::default(),
                        result: None,
                        result_lines: 0,
                        diffs: Vec::new(),
                        parent: None,
                    });
                    thread.plan = vec![
                        PlanItem {
                            content: "設計を確認".into(),
                            status: PlanStatus::Completed,
                        },
                        PlanItem {
                            content: "テストを直す".into(),
                            status: PlanStatus::InProgress,
                        },
                        PlanItem {
                            content: "docs 更新".into(),
                            status: PlanStatus::Pending,
                        },
                    ];
                }
                1 => {
                    let (respond, _rx) = mpsc::unbounded(); // Blocked（承認待ち）
                    let title = SharedString::from("workspace.rs への書き込みを許可しますか");
                    thread.digest = Some(title.clone()); // 実経路（on_event）と同じ素材①
                    thread.pending_permission = Some(PendingPermission {
                        remote_id: new_thread_id(),
                        title,
                        diffs: Vec::new(),
                        raw_input: None,
                        options: Vec::new(),
                        respond,
                        since: std::time::Instant::now(),
                        chat_grantable: Vec::new(),
                    });
                }
                2 => {
                    thread.done = Some(TurnEnd::Completed); // Done（未確認）
                    thread.digest =
                        Some("全 21 test green。次は P2 のニュース常設に進めます。".into());
                }
                _ => {
                    thread.done = Some(TurnEnd::Interrupted); // Done（中断）
                    thread.digest = Some("エラー: 接続が切断されました（exit 1）".into());
                }
            }
        }
        self.sync_running_registry(cx); // レール/フッター/⌘O のロールアップへ反映
        cx.notify();
    }

    /// 閉じた会話の本文・レイアウトをキャッシュ経由で握り続けない。
    fn release_transcript_caches(&mut self) {
        *self.markdown_cache.borrow_mut() = MarkdownBlockCache::default();
        *self.syntax_cache.borrow_mut() = SyntaxHighlightCache::default();
        *self.styled_text_cache.borrow_mut() = StyledTextEntityCache::default();
        *self.link_cache.borrow_mut() = TranscriptLinkCache::default();
        self.transcript_regions.borrow_mut().clear();
    }

    /// テーマを差し替える（テーマセレクタのライブプレビュー / 切替）。composer にも波及させる。
    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme.clone();
        *self.styled_text_cache.borrow_mut() = StyledTextEntityCache::default();
        self.composer
            .update(cx, |composer, cx| composer.set_theme(theme, cx));
        cx.notify();
    }

    /// 新規スレッドを作る公開口（workspace の ⌘⇧A から呼ぶ）。
    pub fn new_thread(&mut self, cx: &mut Context<Self>) {
        self.add_thread(cx);
    }

    /// 初回の案内の終わり（UI-SPEC §12）: 今のスレッドが空ならそれを使い、空でなければ新しく作って、
    /// `agent` に揃える。初回の窓には起動時の空のスレッドが 1 つあり、そのエージェントは案内の前に
    /// 決まっている（案内で別の物をオンにしていれば食い違う）ので、選び直しの道筋で揃える。
    pub fn start_first_thread(&mut self, agent: &str, cx: &mut Context<Self>) {
        let empty = self
            .threads
            .get(self.active)
            .is_some_and(|thread| thread.entries.is_empty() && !thread.running);
        if !empty {
            self.add_thread(cx);
        }
        let current = self
            .threads
            .get(self.active)
            .map(|thread| thread.agent.clone());
        if current.as_deref() != Some(agent) {
            self.select_option(Selector::Agent, SharedString::from(agent.to_string()), cx);
        }
    }

    /// エージェントを決めて新規スレッドを作る（B28・パレット「AI: 新しいスレッド（Codex）」等）。
    /// 作ってから、エージェント選択と同じ道筋（先張りしたセッションを畳んで張り直す）で差し替える。
    pub fn new_thread_with_agent(&mut self, agent: &str, cx: &mut Context<Self>) {
        self.add_thread(cx);
        let current = self
            .threads
            .get(self.active)
            .map(|thread| thread.agent.clone());
        if current.as_deref() != Some(agent) {
            self.select_option(Selector::Agent, SharedString::from(agent.to_string()), cx);
        }
    }

    /// 新規スレッドを作り、その index を返す（編隊グリッドの ＋Agent＝新エージェント起動・M14）。
    /// `add_thread` は末尾に append してそこへ switch するので、新 index = 末尾。
    pub fn new_thread_index(&mut self, cx: &mut Context<Self>) -> usize {
        self.add_thread(cx);
        self.threads.len().saturating_sub(1)
    }

    /// 監督スレッドの確保（P6）: 名前一致のスレッドがあればアクティブ化・無ければ作って改名。
    /// pinned = 名前で再利用（`name_is_custom` を立てて自動命名の上書きも防ぐ）。
    /// 名前で固定スレッドを引き当てる（無ければ作る）。`aliases` は同一スレッドとみなす別名で、
    /// 表示言語を切り替えた後に前の言語の名前で残っているスレッドを拾い直すために使う。
    pub fn ensure_named_thread(
        &mut self,
        name: &str,
        aliases: &[String],
        agent: &str,
        cx: &mut Context<Self>,
    ) -> usize {
        if let Some(index) = self.threads.iter().position(|thread| {
            thread.name.as_ref() == name
                || aliases.iter().any(|alias| alias == thread.name.as_ref())
        }) {
            self.switch_thread(index, cx);
            // 名前で引き当てるスレッドの名前は動かしてはいけない（エージェントの会話名で変わると
            // 次から見つからない）。印の無い行（印を残す前の DB から復元した等）には付け直す。
            let newly_marked = self
                .threads
                .get_mut(index)
                .is_some_and(|thread| !std::mem::replace(&mut thread.name_is_custom, true));
            if newly_marked {
                self.persist_custom_name(index);
            }
            return index;
        }
        let index = self.acquire_thread(Some(agent.to_string()), cx);
        if let Some(thread) = self.threads.get_mut(index) {
            thread.name = SharedString::from(name.to_string());
            thread.name_is_custom = true;
        }
        self.persist_custom_name(index);
        index
    }

    /// スレッドが手一杯か（実行中 or 承認待ち）。監督 wake の「重ねない」判定（P6）。
    pub fn thread_busy(&self, index: usize) -> bool {
        self.threads
            .get(index)
            .is_some_and(|thread| thread.running || thread.pending_permission.is_some())
    }

    /// IPC の spawn 用（P5）: 未使用の空スレッド（entries 無し・未実行）があれば使い回し、
    /// 無ければ新規。`agent` 指定があれば宛先エージェントを差し替える。返り値 = アクティブ化済み index。
    pub fn acquire_thread(&mut self, agent: Option<String>, cx: &mut Context<Self>) -> usize {
        let reusable = self.threads.iter().position(|thread| {
            thread.entries.is_empty() && !thread.running && thread.done.is_none()
        });
        let index = match reusable {
            Some(index) => {
                self.switch_thread(index, cx);
                index
            }
            None => self.new_thread_index(cx),
        };
        if let Some(agent) = agent {
            if let Some(thread) = self.threads.get_mut(index) {
                thread.agent = SharedString::from(agent);
            }
        }
        cx.notify();
        index
    }

    fn toggle_menu(&mut self, selector: Selector, cx: &mut Context<Self>) {
        if selector == Selector::Agent && self.agent_selector_locked() {
            self.open_menu = None;
            cx.notify();
            return;
        }
        self.open_menu = if self.open_menu == Some(selector) {
            None
        } else {
            Some(selector)
        };
        // 一覧を見ようとした時に、ログインを替えていないか確かめ直す（ターミナルでログインし直した後に
        // 前のログインの一覧を出さない・issue #38 H3）。ファイルの更新時刻を見るだけ。
        if self.open_menu.is_some() && selector != Selector::Agent {
            self.refresh_login_fingerprint(cx);
        }
        if self.open_menu.is_some() {
            let current = self.selector_value(selector);
            let selected = self
                .selector_choices(selector, cx)
                .iter()
                .position(|option| option.value == current)
                .unwrap_or(0);
            self.selector_menu_scroll.scroll_to_item(selected);
        }
        cx.notify();
    }

    /// アクティブスレッドのエージェントのログインの指紋を確かめ直す（手元・セッションがまだ無いタブだけ。
    /// 動いているセッションの広告はそのセッションの物が正）。
    fn refresh_login_fingerprint(&mut self, cx: &mut Context<Self>) {
        let Some(thread) = self.threads.get(self.active) else {
            return;
        };
        if thread.command_tx.is_some() || self.dest_host.is_remote() {
            return;
        }
        let Some(agent) = settings::agent_by_label(cx, &thread.agent) else {
            return;
        };
        let usage =
            usage::UsageKey::for_agent(thread.agent.clone(), self.dest_host_label.clone(), cx);
        let env = agent_server_override(agent.id(), cx)
            .map(|agent_override| agent_override.env)
            .unwrap_or_default();
        let login = acp_client::connections::login_fingerprint(agent.id(), &env);
        self.login_fingerprints.insert(usage, login);
    }

    /// 設定が変わった時: 先張りしたまま 1 度も使っていないセッションのうち、今の設定（接続・認証の環境）
    /// なら別の鍵で立つ物を畳んで張り直す（前の接続のまま最初の送信が走らない・issue #38 H3）。
    /// 使ったセッションは畳まない（動いているスレッドは立てた時の接続のまま・次に立てる時から効く）。
    fn retire_stale_prewarms(&mut self, cx: &mut Context<Self>) {
        let stale: Vec<String> = self
            .threads
            .iter()
            .filter(|thread| {
                thread.command_tx.is_some()
                    && !thread.session_used
                    && !thread.running
                    && thread.pending_permission.is_none()
                    && thread.pending_elicitation.is_none()
                    && thread.stock_key.as_ref().is_some_and(|key| {
                        key.usage != self.prospective_stock_key(thread, cx).usage
                    })
            })
            .map(|thread| thread.id.clone())
            .collect();
        if stale.is_empty() {
            return;
        }
        for id in &stale {
            if let Some(thread) = self.threads.iter_mut().find(|thread| &thread.id == id) {
                // 送信路を捨てる＝プロセスも落ちる。通し番号を 0 にして切断のバナーを出さない
                // （[`Self::retire_idle_prewarms`] と同じ畳み方）。広告は前の鍵の物なので捨てる。
                thread.command_tx = None;
                thread.session_serial = 0;
                thread.available_modes.clear();
                thread.configs.clear();
            }
            self.prewarmed.remove(id);
        }
        self.prewarm_order.retain(|id| !stale.contains(id));
        self.schedule_prewarm(cx);
        cx.notify();
    }

    /// Agent は会話の送り先そのもの。1 発でも会話した後に差し替えると、同じ transcript に
    /// 別 AI の文脈が混ざり、復元時にも「このスレッドは誰か」を一意にできないため固定する。
    ///
    /// 判定は**会話が始まったか**（entries / 実行中）だけ。セッションが立っているかは見ない —
    /// 先張り（[`Self::schedule_prewarm`]）で未送信のタブにもセッションが在るので、そこを見ると
    /// 「起動しただけで Agent が選べない」になる。切替時は [`Self::select_option`] が
    /// 先張り済みセッションを畳んで、新しい agent で張り直す。
    fn agent_selector_locked(&self) -> bool {
        self.threads
            .get(self.active)
            .is_some_and(|thread| !thread.entries.is_empty() || thread.running)
    }

    /// セレクタのドロップダウンに出す選択肢。**エージェントが広告したものだけ**を返す。
    ///
    /// 広告が届く前は空（＝メニューを開かせない・ピルは不活性）。necoder が候補を捏造しないのが要点で、
    /// 捏造した綴りは広告と一致せず「選んだのに次回は戻る」を生む。Zed も同じで、`configOptions` が
    /// 来るまでモデル UI 自体を出さない（necoder は場所を保つためにピルは残し、押せなくする）。
    ///
    /// Agent は認証済みのうち**使う**もの（設定の `enabled_agents` に無いものは出さない・O16）。
    fn selector_choices(&self, selector: Selector, cx: &App) -> Vec<SelectorChoice> {
        match self.threads.get(self.active) {
            Some(thread) => self.selector_choices_for(thread, selector, cx),
            None if selector == Selector::Agent => agent_choices(SharedString::default(), cx),
            None => Vec::new(),
        }
    }

    /// [`Self::selector_choices`] を任意のスレッドで引く（スマホの会話の画面は、Mac で見ていないスレッドの
    /// 選択肢も出す・`remote.rs`）。
    fn selector_choices_for(
        &self,
        thread: &Thread,
        selector: Selector,
        cx: &App,
    ) -> Vec<SelectorChoice> {
        if selector == Selector::Agent {
            let mut choices = agent_choices(thread.agent.clone(), cx);
            if thread.chat.is_some() {
                choices.retain(|choice| matches!(choice.value.as_ref(), "Claude Code" | "Codex"));
            }
            return choices;
        }
        // このスレッドのセッションが開いていれば**そのセッションの広告**が正。まだなら同じ agent の
        // 在庫（別タブ・先張りで受け取った物）で代替する。どちらも無ければ空＝ピルは押せない。
        match selector {
            Selector::Mode => {
                let modes = if thread.available_modes.is_empty()
                    || !self.own_advertisement_current(thread, cx)
                {
                    self.stock(thread, cx)
                        .map(|stock| stock.modes.as_slice())
                        .unwrap_or_default()
                } else {
                    thread.available_modes.as_slice()
                };
                modes
                    .iter()
                    .map(|(id, name)| SelectorChoice {
                        value: id.clone(),
                        label: name.clone(),
                    })
                    .collect()
            }
            Selector::Model => self.stocked_config_choices(thread, ConfigCategory::Model, cx),
            Selector::Effort => {
                self.stocked_config_choices(thread, ConfigCategory::ThoughtLevel, cx)
            }
            Selector::Agent => Vec::new(),
        }
    }

    /// 選択肢を「スレッド自身の広告 → 同じ鍵の在庫」の順で引く。スレッド自身の広告は、接続やログインを
    /// 替える前のセッションの物なら使わない（[`Self::own_advertisement_current`]）。
    fn stocked_config_choices(
        &self,
        thread: &Thread,
        category: ConfigCategory,
        cx: &App,
    ) -> Vec<SelectorChoice> {
        if self.own_advertisement_current(thread, cx) {
            let advertised = config_choices(&thread.configs, category);
            if !advertised.is_empty() {
                return advertised;
            }
        }
        self.stock(thread, cx)
            .map(|stock| config_choices(&stock.configs, category))
            .unwrap_or_default()
    }

    /// 今の設定（接続・認証の環境）と宛先でこのスレッドのセッションを立てた時に付く在庫の鍵
    /// （[`Self::start_session`] と同じ作り方・issue #38 H3）。ログインの指紋はファイルを見ずに、最後に
    /// 確かめた値（[`Self::login_fingerprints`]）を使う（描画から呼ぶ）。
    fn prospective_stock_key(&self, thread: &Thread, cx: &App) -> StockKey {
        self.prospective_stock_key_for_agent(thread.agent.clone(), cx)
    }

    /// [`Self::prospective_stock_key`] をエージェントの名前から作る（まだ無いスレッドの在庫を引く・スマホの
    /// 新しいスレッドのシート）。
    fn prospective_stock_key_for_agent(&self, agent: SharedString, cx: &App) -> StockKey {
        let usage = usage::UsageKey::for_agent(agent, self.dest_host_label.clone(), cx);
        let login = self
            .login_fingerprints
            .get(&usage)
            .copied()
            .unwrap_or_default();
        StockKey { usage, login }
    }

    /// [`Self::prospective_stock_key`] を添字で引く（スレッドが無ければエージェントの既定で）。
    fn prospective_stock_key_at(&self, thread_index: usize, cx: &App) -> StockKey {
        match self.threads.get(thread_index) {
            Some(thread) => self.prospective_stock_key(thread, cx),
            None => StockKey {
                usage: usage::UsageKey::for_agent(
                    default_agent_name(cx),
                    self.dest_host_label.clone(),
                    cx,
                ),
                login: 0,
            },
        }
    }

    /// このスレッドの在庫の鍵: セッションが動いていれば立てた時の鍵、無ければ今の設定で立てた時の鍵。
    fn stock_key(&self, thread: &Thread, cx: &App) -> StockKey {
        match (&thread.command_tx, &thread.stock_key) {
            (Some(_), Some(key)) => key.clone(),
            _ => self.prospective_stock_key(thread, cx),
        }
    }

    /// アクティブスレッドが使う接続の名前（設定のチップとカードのエージェントの行に添える）。セッションが
    /// 動いていれば立てた時の接続、無ければ今の設定で手元に立てた時に使う接続（リモートには渡さないので
    /// 出さない）。
    fn active_connection_name(&self, cx: &App) -> Option<SharedString> {
        let thread = self.threads.get(self.active)?;
        self.stock_key(thread, cx)
            .usage
            .connection
            .map(|connection| connection.name)
    }

    /// このスレッドに出す在庫（同じ鍵で別のタブ・先張りが受け取った広告）。
    fn stock(&self, thread: &Thread, cx: &App) -> Option<&AgentAdvertisement> {
        self.catalog.get(&self.stock_key(thread, cx))
    }

    /// スレッド自身の広告（`configs` / `available_modes`）を出してよいか: セッションが動いている、または
    /// 前のセッションを今と同じ鍵で立てた（接続・ログインを替えた後は、前の接続のモデルを出さない）。
    fn own_advertisement_current(&self, thread: &Thread, cx: &App) -> bool {
        thread.command_tx.is_some()
            || thread
                .stock_key
                .as_ref()
                .is_some_and(|key| *key == self.prospective_stock_key(thread, cx))
    }

    /// 現在の選択を **value_id** で返す（未選択なら空）。比較・保存・送信はこの値だけを使う。
    fn selector_value(&self, selector: Selector) -> SharedString {
        self.threads
            .get(self.active)
            .map(|thread| match selector {
                Selector::Agent => thread.agent.clone(),
                Selector::Mode => thread.permission_mode.clone(),
                Selector::Model => thread.model.clone(),
                Selector::Effort => thread.effort.clone(),
            })
            .unwrap_or_default()
    }

    /// ピルに出す文字。value_id を広告の表示名へ引き直す（描画専用・どこにも保存しない）。
    ///
    /// 広告がまだ無い間は value_id をそのまま出す。嘘をつかず、かつ復元した選択が消えて見えない。
    /// 値も広告も無ければ [`SELECTOR_UNSET`]。
    /// テスト用の入口。描画側は `render_selector_pill` が選択肢を 1 回だけ作って `label_for` を直接呼ぶ
    /// （毎フレーム 2 度 Vec を作らないため）。規則そのものは `label_for` に一本化してある。
    #[cfg(test)]
    fn selector_label(&self, selector: Selector, cx: &App) -> SharedString {
        label_for(
            &self.selector_choices(selector, cx),
            &self.selector_value(selector),
        )
    }

    /// 選択ピルの値を**このスレッドに**反映（Model/Effort は `session/set_config_option`、
    /// Mode は `session/set_mode` を実際に送る）。
    ///
    /// Agent だけは**グローバル既定（`default_agent`）を触らない** — どのエージェントを使うかは
    /// 環境の選択で、1 スレッドの都合で全体が動くと事故になる（ドリフト禁止・DECISIONS §8）。
    /// 一方 **Model / Effort / Mode は agent ごとに sticky**（2026-08-17）: 作業のたびに選び直す種類の
    /// 設定なので、選んだ **value_id** を `agent_config_defaults[今の agent の id]` へ書き戻し、
    /// その agent の次スレッドがそれで開く。agent を跨いでも語彙が混ざらない。
    /// 既定を「動かさない」（§8＝default_agent）ことと「覚える」（per-agent sticky）の線をここで引いている。
    fn select_option(&mut self, selector: Selector, value: SharedString, cx: &mut Context<Self>) {
        // 席のスレッドの権限モードとエージェントは necoder が決める（FLEET-V2 §5.8-2）。選ぶと決まりが
        // 外れるので受けない。ユーザーの既定（sticky）にも書かない。
        if matches!(selector, Selector::Mode | Selector::Agent)
            && self
                .threads
                .get(self.active)
                .is_some_and(|thread| thread.seat.is_some())
        {
            self.open_menu = None;
            cx.notify();
            return;
        }
        if selector == Selector::Agent
            && (self.agent_selector_locked()
                || (self.chat_mode && !matches!(value.as_ref(), "Claude Code" | "Codex")))
        {
            self.open_menu = None;
            cx.notify();
            return;
        }
        // agent を差し替えた場合だけ、畳んだセッションを新しい agent で張り直す（借用が明けてから）。
        let mut agent_changed: Option<String> = None;
        // sticky の宛先は「今アクティブなスレッドの agent」。選んだ値をその agent にだけ紐づける。
        // 保存するのは **広告された value_id そのまま**（`value` は menu 行の `SelectorChoice::value`）。
        let active_agent_id = self
            .threads
            .get(self.active)
            .and_then(|thread| settings::agent_by_label(cx, thread.agent.as_ref()))
            .map(|agent| agent.id().to_string());
        // Chat の権限モードは Chat の記憶へ（エディタの「聞かずに進める」と混ぜない）。
        let chat_mode_choice = selector == Selector::Mode
            && self
                .threads
                .get(self.active)
                .is_some_and(|thread| thread.chat.is_some());
        if chat_mode_choice {
            let mut modes = settings::get(cx).chat.permission_modes;
            if let Some(agent_id) = &active_agent_id {
                modes.insert(agent_id.clone(), value.to_string());
            }
            let result = settings::set_nested_user_value(
                cx,
                "chat",
                "permission_modes",
                serde_json::json!(modes),
            );
            self.report_settings_save(result, cx);
            // 旧設定を Claude 用に保つ（既存ユーザーの移行）。
            let result = if active_agent_id.as_deref() == Some("claude") {
                settings::set_nested_user_value(
                    cx,
                    "chat",
                    "permission_mode",
                    serde_json::json!(value.to_string()),
                )
            } else {
                Ok(())
            };
            self.report_settings_save(result, cx);
        } else if let (Some(agent_id), Some(config_id)) = (active_agent_id, selector.config_id()) {
            let result = settings::set_agent_config_default(cx, &agent_id, config_id, &value);
            self.report_settings_save(result, cx);
        }
        if let Some(thread) = self.threads.get_mut(self.active) {
            match selector {
                Selector::Agent => {
                    // 未送信スレッドのエージェントだけ差し替える。会話開始後は上の guard で固定。
                    // default_agent は巻き添え保存しない（グローバル既定のドリフト防止）。
                    thread.agent = value.clone();
                    // 切り替え先 agent の sticky（モデル/思考量/モード）で開き直す。無ければ vendor
                    // フォールバック — Claude の sticky を Codex へ持ち込むとメニューが Claude 一色になる。
                    apply_agent_sticky(thread, cx);
                    if thread.chat.is_some() {
                        thread.permission_mode = chat::chat_start_mode(&value, cx);
                    }
                    // 先張り済みのセッションは**前の agent のプロセス**。送信路を捨てると
                    // `run_session` が抜けてプロセスも落ちる。広告とセッション id も前の agent の
                    // 物なので一緒に捨て、下で新しい agent に張り直す。
                    thread.command_tx = None;
                    // 通し番号も外す: 前のプロセスが落ちるまでに送ってくる知らせ（広告・開始）を捨て、
                    // 終わった時に切断のバナーも出さない（意図して替えた）。
                    thread.session_serial = 0;
                    thread.acp_session_id = None;
                    thread.available_modes.clear();
                    thread.configs.clear();
                    // slash コマンドと目標も前の agent の物（新しい agent の在庫か広告で埋まる）。
                    thread.commands.clear();
                    thread.goal = None;
                    thread.session_lost = false;
                    thread.session_note = None;
                    agent_changed = Some(thread.id.clone());
                }
                Selector::Mode => {
                    // `value` は mode_id。逆引きが要らないので「引けなくて無送信」が起きない。
                    thread.permission_mode = value.clone();
                    thread.current_mode_id = value.clone();
                    if let Some(command_tx) = &thread.command_tx {
                        command_tx
                            .unbounded_send(SessionCommand::SetMode(value.to_string()))
                            .ok();
                    }
                    // 承認待ちの最中に bypass へ切り替えたら、その場で Allow を返す。
                    // `set_mode` はターン中 deferred（acp_client）で今のターンには効かないため、
                    // ここで畳まないと「bypass にしたのに止まったまま」になる。checkpoint は
                    // リクエスト受信時に記録済み＝手動 Allow と同じ一本道。
                    if is_bypass_mode(&value) {
                        if let Some(pending) = thread.pending_permission.take() {
                            let choice = pending
                                .options
                                .iter()
                                .position(|option| {
                                    matches!(
                                        option.kind,
                                        PermissionKind::Allow | PermissionKind::AllowAlways
                                    )
                                })
                                .unwrap_or(0);
                            pending.respond.unbounded_send(choice).ok();
                        }
                    }
                }
                Selector::Model => {
                    thread.model = value.clone();
                    send_set_config(thread, ConfigCategory::Model, &value);
                }
                Selector::Effort => {
                    thread.effort = value.clone();
                    send_set_config(thread, ConfigCategory::ThoughtLevel, &value);
                }
            }
        }
        if let Some(thread_id) = agent_changed {
            if self.chat_mode {
                let result = settings::set_nested_user_value(
                    cx,
                    "chat",
                    "agent",
                    serde_json::json!(value.to_string()),
                );
                self.report_settings_save(result, cx);
                self.persist_thread(self.active);
            }
            // 前の agent の試行履歴は無効。新しい agent で先に繋いで、ピルの一覧を入れ替える。
            self.prewarmed.remove(&thread_id);
            self.schedule_prewarm(cx);
        }
        self.sync_running_registry(cx); // bypass 切替で承認待ちを畳んだ場合の Blocked 表示更新
        self.open_menu = None;
        cx.notify();
    }

    /// ＋context の候補を開閉する。開いたら絞り込み欄へフォーカスを移し（キーを受けるのは
    /// ドロップダウン側の `on_key_down`）、閉じたら composer へ返す（#39）。
    fn toggle_context_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.context_menu_open {
            self.close_context_menu(window, cx);
            return;
        }
        self.context_menu_open = true;
        self.context_query.clear();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.context_focus = Some(focus);
        self.open_menu = None; // セレクタメニューと排他
        cx.notify();
    }

    /// ＋context の候補を閉じて composer へフォーカスを返す（トグル・Esc・候補の選択の共通の出口）。
    /// 閉じたドロップダウンにフォーカスを残すと、宛先がツリーから消えて全キーが効かなくなる。
    fn close_context_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.context_menu_open = false;
        self.context_focus = None;
        self.focus_composer(window, cx);
        cx.notify();
    }

    /// コンテキストにファイルを追加（重複は無視）してメニューを閉じる。
    fn add_context(&mut self, path: SharedString, cx: &mut Context<Self>) {
        if let Some(thread) = self.threads.get_mut(self.active) {
            if !thread.context.contains(&path) {
                thread.context.push(path);
            }
        }
        self.context_menu_open = false;
        self.context_focus = None;
        self.persist_chat_state(self.active);
        cx.notify();
    }

    fn remove_context(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(thread) = self.threads.get_mut(self.active) {
            if index < thread.context.len() {
                let removed = thread.context.remove(index);
                self.context_labels.remove(&removed);
            }
        }
        self.persist_chat_state(self.active);
        cx.notify();
    }

    /// composer に貼り付けられた画像（スクリーンショットなど）を添付にする。実体はキャッシュへ置く —
    /// ユーザーの成果物ではないので、チャットのフォルダにもプロジェクトにも置かない。
    /// アクティブなスレッドの添付に積み、送信時に ACP の image ブロックで送る（送信経路は従来どおり）。
    /// 戻り値は添付になったパス（送れない形式・保存できなかった時は `None`）。
    pub fn attach_pasted_image(
        &mut self,
        image: &editor_view::PastedImage,
        cx: &mut Context<Self>,
    ) -> Option<SharedString> {
        let directory = paths::cache_dir().map(|cache| cache.join("chat-paste"))?;
        self.attach_image_in(image, &directory, cx)
    }

    /// 画像を `directory` に書いて添付にする（[`Self::attach_pasted_image`] の本体・テストは一時フォルダ）。
    fn attach_image_in(
        &mut self,
        image: &editor_view::PastedImage,
        directory: &Path,
        cx: &mut Context<Self>,
    ) -> Option<SharedString> {
        let extension = match image.format {
            gpui::ImageFormat::Png => "png",
            gpui::ImageFormat::Jpeg => "jpg",
            gpui::ImageFormat::Webp => "webp",
            gpui::ImageFormat::Gif => "gif",
            // SVG・BMP・TIFF は image ブロックで送れる形式ではない。
            _ => return None,
        };
        let path = directory.join(format!("paste-{}.{extension}", new_thread_id()));
        let written =
            std::fs::create_dir_all(directory).and_then(|()| std::fs::write(&path, &image.bytes));
        match written {
            Ok(()) => {
                let path = SharedString::from(path.display().to_string());
                self.add_context(path.clone(), cx);
                Some(path)
            }
            Err(error) => {
                eprintln!("貼り付けた画像を保存できない: {error}");
                None
            }
        }
    }

    /// 画像を添付にして、添付チップに `label` を出す（Design Mode の要素の切り抜き）。
    /// 添付にできなかったら `false`。
    pub fn attach_labeled_image(
        &mut self,
        image: &editor_view::PastedImage,
        label: SharedString,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(path) = self.attach_pasted_image(image, cx) else {
            return false;
        };
        self.context_labels.insert(path, label);
        cx.notify();
        true
    }

    /// composer の本文（送信前の下書き）。
    pub fn composer_text(&self, cx: &App) -> String {
        self.composer.read(cx).plain_text()
    }

    /// composer の本文の末尾へ文章を足す（Design Mode の要素の説明など）。**送信はしない** —
    /// 人が確かめて送る。本文が既にあれば空行を挟み、何度でも足せる（複数の要素を 1 通で送れる）。
    pub fn append_to_composer(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = text.trim_end();
        if text.is_empty() {
            return;
        }
        let current = self.composer.read(cx).plain_text();
        let current = current.trim_end();
        let next = if current.is_empty() {
            text.to_string()
        } else {
            format!("{current}\n\n{text}")
        };
        self.composer
            .update(cx, |composer, cx| composer.set_plain_text(&next, cx));
        cx.notify();
    }

    /// composer の末尾へ引用（選んだ行の場所と抜粋・O29）を足し、その下の空の行にキャレットを置く
    /// （改行を打たずに注記を書き始められる＝Enter 送信の設定で、改行のつもりの Enter で引用だけを
    /// 送ってしまわない）。**送信はしない**。
    pub fn append_quote_to_composer(&mut self, quote: &str, cx: &mut Context<Self>) {
        self.append_to_composer(quote, cx);
        let text = format!("{}\n", self.composer.read(cx).plain_text());
        self.composer
            .update(cx, |composer, cx| composer.set_plain_text(&text, cx));
    }

    /// ドロップされたファイルパスを @メンションに加える（プロジェクト root 配下なら相対、外なら絶対）。
    /// D&D（Finder / エクスプローラ）→ context 参照の受け口。
    fn add_context_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        let display = self
            .dest_cwd
            .as_deref()
            .and_then(|root| path.strip_prefix(root).ok())
            .map(|relative| relative.to_string_lossy().to_string())
            .unwrap_or_else(|| path.to_string_lossy().to_string());
        self.add_context(SharedString::from(display), cx);
    }

    /// composer 下部の選択ピル（Zed 風。クリックでドロップダウン）。
    /// composer 下部の選択コントロール。Zed 流の「テキスト + シェブロン」＝**枠も塗りも無し**、
    /// hover でだけ薄く面が出る。開いている時だけラベルをスレッド色（accent）にする（チップにしない）。
    fn render_selector_pill(&self, selector: Selector, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.clone();
        // 選択肢は 1 回だけ作り、ラベルと不活性判定の両方をここから導く（描画のたびに 2 度作らない）。
        let choices = self.selector_choices(selector, cx);
        let current = self.selector_value(selector);
        let value = label_for(&choices, &current);
        let is_open = self.open_menu == Some(selector);
        // 選択肢が 1 つも無い＝まだ広告が届いていない。**押せるのに何も出ない**面を作らないため、
        // シェブロンを外してクリックも受けない（JOURNAL 2026-07-27「押せるのに死んでいる画面」の教訓）。
        let locked =
            (selector == Selector::Agent && self.agent_selector_locked()) || choices.is_empty();
        let accent = self.active_color();
        let (id, mut tip): (&'static str, String) = match selector {
            Selector::Agent => ("pill-agent", i18n::t!("agent.pill_agent")),
            Selector::Mode => ("pill-mode", i18n::t!("agent.pill_mode")),
            Selector::Model => ("pill-model", i18n::t!("agent.pill_model")),
            Selector::Effort => ("pill-effort", i18n::t!("agent.pill_effort")),
        };
        if locked && selector == Selector::Agent && self.agent_selector_locked() {
            tip = i18n::t!("agent.pill_agent_locked");
        } else if locked {
            tip = i18n::t!("agent.pill_awaiting_agent");
        }
        // 接続（issue #38 H3 / §5-2）: Claude Code に他社の接続を挿しても中身を隠さない。エージェントの
        // ピルに接続の名前を添える（動いているセッションは立てた時の接続・まだなら今の設定で使う接続）。
        let connection = (selector == Selector::Agent)
            .then(|| self.active_connection_name(cx))
            .flatten();
        if let Some(connection) = &connection {
            tip = format!(
                "{tip}\n{}",
                i18n::t!("agent.pill_connection", "connection" => connection.as_ref())
            );
        }
        let label_color = if is_open { accent } else { theme.fg1 };
        let mut pill = div()
            .id(id)
            .relative() // ドロップダウンをこのピル基準で絶対配置する（位置ズレを防ぐ）
            .flex()
            .items_center()
            .gap(px(3.))
            .px(px(5.))
            .py(px(2.))
            .rounded(px(4.))
            .text_size(px(11.))
            .text_color(label_color)
            .when(is_open, |element| element.bg(theme.bg2))
            // エージェントピルだけブランドバッジ（タブ / List 行と同一在庫）。開かなくても宛先が一目になる。
            .when(selector == Selector::Agent, |element| {
                element.child(agent_badge(&value, 12.))
            })
            .child(
                div()
                    .min_w_0()
                    .max_w(px(SELECTOR_PILL_MAX_WIDTH))
                    .truncate()
                    .child(value.clone()),
            )
            .when_some(connection, |element, connection| {
                element.child(
                    div()
                        .text_color(theme.fg2)
                        .child(SharedString::from(format!("· {connection}"))),
                )
            })
            .tooltip(Tooltip::text(tip, theme.clone()));
        if !locked {
            pill = pill
                .cursor_pointer()
                // 塗りは hover と open の時だけ薄く。テキストは hover で少し明るく。
                .hover(|style| {
                    style
                        .bg(theme.bg2)
                        .text_color(if is_open { accent } else { theme.fg0 })
                })
                .child(div().text_size(px(8.)).text_color(theme.fg2).child("▾"))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _window, cx| {
                        // menu の mouse-down-out が先に閉じても、開いていたピルの再 open を防ぐ。
                        if is_open {
                            this.open_menu = None;
                            cx.notify();
                        } else {
                            this.toggle_menu(selector, cx);
                        }
                    }),
                );
        }
        // 開いている時、このピルの真上にドロップダウンを出す（ピル基準なのでズレない）。最前面に描く:
        // GPUI は枠線を子の後に描くので、背の低い composer（Fleet の埋め込み）で枠をまたぐと透ける。
        pill.when(is_open, |element| {
            element.child(gpui::deferred(self.render_selector_menu(selector, cx)).with_priority(1))
        })
    }

    /// 開いている選択ピルのドロップダウン（アクティブスレッドに値を設定）。ピルの子として絶対配置し、
    /// **ピルの真上**に開く。右寄りのピル（Model/Effort）は右端揃えにしてパネル外へはみ出さない。
    /// 出現時に一度だけ fade-in + 少し下からせり上がる（with_animation・oneshot＝idle 0% 維持）。
    fn render_selector_menu(&self, selector: Selector, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = self.theme.clone();
        let current = self.selector_value(selector);
        // エージェントが広告した実選択肢だけ。necoder は候補を捏造しない。
        let options = self.selector_choices(selector, cx);
        let align_right = matches!(selector, Selector::Model | Selector::Effort);
        div()
            .absolute()
            .bottom(px(24.)) // ピル（高さ ~20）の少し上に開く
            .when(align_right, |element| element.right(px(0.)))
            .when(!align_right, |element| element.left(px(0.)))
            .min_w(px(180.))
            .max_w(px(SELECTOR_MENU_MAX_WIDTH))
            .bg(theme.bg2)
            .border_1()
            .border_color(theme.border)
            .rounded(px(8.))
            .shadow(vec![gpui::BoxShadow::new(
                px(0.),
                px(6.),
                gpui::hsla(0., 0., 0., 0.4),
            )
            .blur_radius(px(16.))])
            .p(px(4.))
            // 下の transcript へクリック・ホイールを通さない。
            .occlude()
            // タブ、transcript、別のピル、パネル外を含め、どこか他を押したら閉じる。
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.open_menu = None;
                cx.notify();
            }))
            .child(
                div()
                    .id("selector-options")
                    .flex()
                    .flex_col()
                    .max_h(px(SELECTOR_MENU_MAX_HEIGHT))
                    .overflow_y_scroll()
                    .track_scroll(&self.selector_menu_scroll)
                    .children(
                        options
                            .into_iter()
                            .enumerate()
                            .map(|(option_index, option)| {
                                // 一致判定は **value_id で**。表示名で比べると綴り違いで選択中が消える。
                                let selected = option.value == current;
                                let long =
                                    option.label.chars().count() > SELECTOR_LABEL_TOOLTIP_CHARS;
                                div()
                                    .id(("selector-option", option_index))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .px(px(9.))
                                    .py(px(5.))
                                    .rounded(px(5.))
                                    .text_size(px(12.))
                                    .text_color(if selected { theme.fg0 } else { theme.fg1 })
                                    .cursor_pointer()
                                    .when(selected, |element| element.bg(theme.bg3))
                                    .hover(|style| style.bg(theme.bg3))
                                    // エージェント選択だけブランドバッジ付き（Mode/Model/Effort は文字のみ）
                                    .when(selector == Selector::Agent, |element| {
                                        element.child(agent_badge(&option.label, 14.))
                                    })
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .truncate()
                                            .child(option.label.clone()),
                                    )
                                    .when(long, |element| {
                                        element.tooltip(Tooltip::text(
                                            option.label.to_string(),
                                            theme.clone(),
                                        ))
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _window, cx| {
                                            cx.stop_propagation(); // ピルの toggle が再発火して開き直すのを防ぐ
                                            this.select_option(selector, option.value.clone(), cx)
                                        }),
                                    )
                            }),
                    ),
            )
            .with_animation(
                "selector-menu",
                Animation::new(std::time::Duration::from_millis(120))
                    .with_easing(gpui::ease_out_quint()),
                |element, delta| {
                    element
                        .opacity(delta)
                        .bottom(px(24.0 - 6.0 * (1.0 - delta)))
                },
            )
            .into_any_element()
    }

    /// アクション（⌘Enter）ハンドラ。実処理は [`Self::submit`]。
    fn on_submit(&mut self, _: &SubmitPrompt, _window: &mut Window, cx: &mut Context<Self>) {
        self.submit(cx);
    }

    /// ⌘W: アクティブスレッドを閉じる（× ボタンと同じ。最後の1枚は残す）。
    fn on_close_thread(
        &mut self,
        _: &CloseActiveThread,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.remove_thread(self.active, cx);
    }

    /// composer の内容をアクティブスレッドへ積み、**常駐 ACP セッション**へ prompt を送る（空なら無視）。
    /// 応答は `run_session` からのイベントを [`Self::on_event`] で**逐次** transcript に反映する（ストリーミング）。
    ///
    /// 先頭が `!` の本文はシェルのコマンドとして走らせ、エージェントには送らない（`shell.rs`・#37）。
    /// **`!` を解釈するのはここ（人が composer から送った時）だけ** — ほかの入口（スマホ・`ne` / MCP・
    /// Captain・Fleet の注記・キュー・steer）は `send_prompt_*` を通り、`!` は文のまま届く。
    /// エージェントの生成中でも待たずに走らせる（キューに積むと、後で文として送られてしまう）。
    fn submit(&mut self, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).plain_text();
        if let Some(command) = shell::shell_command_input(&text) {
            self.run_shell_command(self.active, command, cx);
            return;
        }
        let prompt = text.trim().to_string();
        if prompt.is_empty() {
            return;
        }
        if let Some(name) = fork_command(&prompt) {
            self.fork_active_thread(name, cx);
            return;
        }
        if let Some(thread) = self.threads.get(self.active) {
            cx.emit(PanelEvent::HumanSend {
                thread: thread.name.clone(),
                text: prompt.clone(),
            });
        }
        self.composer.update(cx, |composer, cx| composer.clear(cx));
        if let Some(thread) = self.threads.get_mut(self.active) {
            thread.draft.clear();
        }
        // 生成中（Working / Blocked）は即送信せずキューへ積む。ターン完了で先頭から自動フラッシュ。
        // 割り込んで今すぐ送りたい時は宛先チップ横の「今すぐ」（steer）を使う（キューを介さない）。
        let running = self
            .threads
            .get(self.active)
            .is_some_and(|thread| thread.running);
        if running {
            if let Some(thread) = self.threads.get_mut(self.active) {
                thread.queued_prompts.push(prompt);
            }
            cx.notify();
            return;
        }
        self.send_prompt_text(prompt, cx);
    }

    /// アクティブスレッドのキューを流す（スレッド切替時に呼ぶ）。
    fn flush_queued_prompt(&mut self, cx: &mut Context<Self>) {
        self.flush_queued_prompt_at(self.active, cx);
    }

    /// キューに積んだ prompt があれば先頭を送る（ターン完了時・スレッド切替時に呼ぶ）。
    /// **そのスレッドが idle の時だけ**流す。送信は指定のスレッド宛てなので表示中のタブは変えない
    /// （外から積まれた送信待ち＝変更レビューの注記などが、裏のタブでもターン完了で届く）。
    ///
    /// 認証切れで止まっている間は流さない（再ログイン前に送っても同じ失敗を重ねるだけ。
    /// 再接続で直近の指示を送り直した後、そのターン完了で改めてキューが流れる）。
    fn flush_queued_prompt_at(&mut self, thread_index: usize, cx: &mut Context<Self>) {
        let next = self.threads.get_mut(thread_index).and_then(|thread| {
            // 差し込みの応答を待っている間も流さない: 受け取られなかったらその行が先頭に戻り、
            // 次のターンとして先に送られる（順番を守る）。
            if thread.running
                || thread.auth_required
                || thread.steering.is_some()
                || thread.queued_prompts.is_empty()
            {
                None
            } else {
                Some(thread.queued_prompts.remove(0))
            }
        });
        if let Some(prompt) = next {
            self.send_prompt_entry(thread_index, prompt, None, cx);
        }
    }

    /// 送信待ちの行を今すぐ送る（行の「今すぐ」・UI-SPEC §6 の送信待ち）。待機中は即送信。生成中は、
    /// エージェントが差し込みを広告していれば（[`Thread::steerable`]）**ターンを止めずに**差し込む
    /// （[`Self::steer_queued_prompt`]・途中のツール作業を捨てない）。広告が無い相手と slash コマンド
    /// （ターンの頭でしか効かない）は**現ターンを中断してから**先頭として送る — ACP は生成中に届いた
    /// prompt を deferred に回す（＝そのままでは割り込めず、しかも UI の running が取り残される）ため、
    /// cancel を挟んで確実に新ターンとして送る。差し込みの応答を待っている間は押せない（1 本ずつ）。
    fn send_queued_now(&mut self, queue_index: usize, cx: &mut Context<Self>) {
        let thread_index = self.active;
        let Some(thread) = self.threads.get(thread_index) else {
            return;
        };
        if queue_index >= thread.queued_prompts.len() || thread.steering.is_some() {
            return;
        }
        if !thread.running {
            // idle: 即送れる。
            if let Some(prompt) = self
                .threads
                .get_mut(thread_index)
                .map(|thread| thread.queued_prompts.remove(queue_index))
            {
                self.send_prompt_text(prompt, cx);
            }
            return;
        }
        if thread.steerable && !is_slash_command(&thread.queued_prompts[queue_index]) {
            self.steer_queued_prompt(thread_index, queue_index, cx);
            return;
        }
        // 対象を先頭へ寄せ、現ターンを中断。中断完了（TurnEnded）で `flush_queued_prompt` が
        // 先頭＝この prompt を新ターンとして送る（running も正しく立つ）。
        if let Some(thread) = self.threads.get_mut(thread_index) {
            let prompt = thread.queued_prompts.remove(queue_index);
            thread.queued_prompts.insert(0, prompt);
        }
        self.cancel_turn(thread_index, cx);
    }

    /// 送信待ちの行を実行中のターンへ差し込む（`_session/steering`・ARCHITECTURE §7.6）。中身は
    /// 普通の送信と同じく組む（添付・スレッドの前置き・`!` の結果）。行は応答が届くまで
    /// [`Thread::steering`] に移す（カードでは先頭に `差し込み中…`）。送信路が死んでいたら行を戻して
    /// 中断に落とす（`cancel_turn` がローカルで畳む）。
    fn steer_queued_prompt(
        &mut self,
        thread_index: usize,
        queue_index: usize,
        cx: &mut Context<Self>,
    ) {
        // 結果（`AgentEvent::Steered`）と突き合わせる id。前のセッションの残響を取り違えないよう、
        // パネル全体で使い回さない。
        static NEXT_STEER_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let Some(prompt) = self
            .threads
            .get_mut(thread_index)
            .filter(|thread| queue_index < thread.queued_prompts.len())
            .map(|thread| thread.queued_prompts.remove(queue_index))
        else {
            return;
        };
        let ComposedPrompt {
            text,
            images,
            image_paths,
            shell_delivered,
            handoff,
        } = self.compose_prompt(thread_index, &prompt, None);
        let id = NEXT_STEER_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let sent = self
            .threads
            .get(thread_index)
            .and_then(|thread| thread.command_tx.as_ref())
            .is_some_and(|command_tx| {
                command_tx
                    .unbounded_send(SessionCommand::Steer { id, text, images })
                    .is_ok()
            });
        let Some(thread) = self.threads.get_mut(thread_index) else {
            return;
        };
        if !sent {
            thread.queued_prompts.insert(0, prompt);
            self.cancel_turn(thread_index, cx);
            return;
        }
        thread.steering = Some(PendingSteer {
            id,
            prompt,
            image_paths,
            shell_delivered,
            handoff,
        });
        cx.notify();
    }

    /// 差し込みの結果（`AgentEvent::Steered`）。受け取られたら（`Injected` / `StartedTurn`）**その時点の
    /// transcript の末尾**に人の発話として出し、添付などを渡し済みにする（UI-SPEC §6 の送信待ち）。
    /// 受け取られなかったら行を送信待ちの先頭へ戻す: ターンがもう無かった（`TurnOver`）なら次のターン
    /// として送り（生成中ならターンの終わりのフラッシュに任せる）、拒まれた（`Refused`）なら理由を
    /// 1 行出して「中断 → 送り直し」に落ちる。
    fn on_steered(
        &mut self,
        thread_index: usize,
        id: u64,
        outcome: SteerOutcome,
        cx: &mut Context<Self>,
    ) {
        let active = self.active;
        let Some(thread) = self.threads.get_mut(thread_index) else {
            return;
        };
        // 待っている差し込みと違う id は、立て直す前のセッションの残響（その行は送信待ちへ戻し済み）。
        let Some(steer) = thread.steering.take_if(|steer| steer.id == id) else {
            return;
        };
        let running = thread.running;
        match outcome {
            SteerOutcome::Injected | SteerOutcome::StartedTurn => {
                // 直前の本文はここで伸び止まる（以後のチャンクは差し込みの下の新しい本文になる）。
                // 最後に測ったのは前のフレームなので、測り直させる。
                let previous_tail = thread.entries.len().checked_sub(1);
                thread.entries.push(Entry::User(user_entry_text(
                    &steer.prompt,
                    &steer.image_paths,
                )));
                thread
                    .context
                    .retain(|path| !steer.image_paths.contains(path));
                if let Some(delivered) = &steer.shell_delivered {
                    shell::mark_shell_runs_delivered(&mut thread.entries, delivered);
                }
                if steer.handoff {
                    thread.handoff_preamble = None;
                }
                let now = now_unix_ms();
                thread.last_input_at_ms = Some(now);
                thread.last_active_at_ms = now;
                thread.last_prompt = Some(SharedString::from(steer.prompt));
                if let Some(previous_tail) = previous_tail.filter(|_| thread_index == active) {
                    self.transcript_list
                        .remeasure_items(previous_tail..previous_tail + 1);
                }
                // ターンの後に受け取られた差し込み（ターンの終わりのフラッシュは待っていた）は、ここで
                // 次を流す。Codex が自分で始めたターン（`StartedTurn`）の最中には流さない
                // （ARCHITECTURE §7.6 の既知の端）。
                if !running && outcome == SteerOutcome::Injected {
                    self.flush_queued_prompt_at(thread_index, cx);
                }
            }
            SteerOutcome::TurnOver => {
                thread.queued_prompts.insert(0, steer.prompt);
                if !running {
                    self.flush_queued_prompt_at(thread_index, cx);
                }
            }
            SteerOutcome::Refused(reason) => {
                thread.queued_prompts.insert(0, steer.prompt);
                thread
                    .entries
                    .push(Entry::Agent(SharedString::from(i18n::t!(
                        "agent.steer_refused",
                        "reason" => reason
                    ))));
                if running {
                    self.cancel_turn(thread_index, cx);
                } else {
                    self.flush_queued_prompt_at(thread_index, cx);
                }
            }
        }
        cx.notify();
    }

    /// 撮影用（`NECODER_QUEUE_PROBE`）: アクティブなスレッドを生成中にして送信待ちを積む。エージェントは
    /// 起こさない（送信路は持たない）。`injected` は差し込みの結果を実経路（[`Self::on_steered`]）で通す。
    #[cfg(debug_assertions)]
    fn seed_queue_probe(&mut self, mode: &str, cx: &mut Context<Self>) {
        let active = self.active;
        let Some(thread) = self.threads.get_mut(active) else {
            return;
        };
        thread.entries.push(Entry::User(
            "ログイン画面のバリデーションを直して、テストも足して".into(),
        ));
        thread.entries.push(build_step_entry(ToolCallInfo {
            id: "queue-probe-test".to_string(),
            title: Some("cargo test -p auth".to_string()),
            kind: Some(acp_client::ToolCallKind::Execute),
            locations: Vec::new(),
            diffs: Vec::new(),
            output: None,
            completed: None,
            parent: None,
        }));
        thread.entries.push(Entry::Agent(
            "テストを流しています。落ちているのは `validate_email` の空文字の扱いです。".into(),
        ));
        thread.running = true;
        thread.turn_started_at = Some(std::time::Instant::now());
        thread.steerable = mode != "interrupt";
        thread.queued_prompts = vec![
            "エラーメッセージも日本語にして".to_string(),
            "/compact".to_string(),
        ];
        if matches!(mode, "steering" | "injected") {
            thread.steering = Some(PendingSteer {
                id: 0,
                prompt: "やっぱり README の手順も直して".to_string(),
                image_paths: Vec::new(),
                shell_delivered: None,
                handoff: false,
            });
        }
        if mode == "injected" {
            self.on_steered(active, 0, SteerOutcome::Injected, cx);
            self.on_event(
                active,
                AgentEvent::AgentChunk(
                    "了解です。テストが通ったら README の手順も直します。".into(),
                ),
                cx,
            );
        }
        self.reset_transcript_list(true);
        cx.notify();
    }

    /// キューから prompt を取り消す（宛先チップ横の ✕ から）。
    fn remove_queued_prompt(&mut self, queue_index: usize, cx: &mut Context<Self>) {
        if let Some(thread) = self.threads.get_mut(self.active) {
            if queue_index < thread.queued_prompts.len() {
                thread.queued_prompts.remove(queue_index);
                cx.notify();
            }
        }
    }

    /// composer の本文から `/` 補完の局面を読み直す（composer の notify ごと・O2）。
    /// `!` のコマンド（シェルモード・#37）かどうかもここで読み直す（composer の下のヒント）。
    fn refresh_slash_state(&mut self, cx: &mut Context<Self>) {
        let composer = self.composer.read(cx);
        let first_line = composer.first_line_text();
        // 全文を複製するのは先頭が `!` の時だけ（点滅の notify ごとに本文を写さない）。
        let shell_input = first_line.starts_with('!')
            && shell::shell_command_input(&composer.plain_text()).is_some();
        let single_line = composer.buffer().len_bytes() == first_line.len();
        let input = slash_input(&first_line, single_line, composer.has_marked_text());
        // シェルモードの間はキャレットを syn-mac に（スレッド切替などがスレッド色へ塗り直しても戻す）。
        let accent = if shell_input {
            self.theme.syntax.macro_
        } else {
            self.active_color()
        };
        if composer.accent() != accent {
            self.composer
                .update(cx, |composer, cx| composer.set_accent(accent, cx));
        }
        if shell_input != self.shell_input {
            self.shell_input = shell_input;
            cx.notify();
        }
        if input == self.slash.input {
            return;
        }
        if input == SlashInput::Inactive {
            self.slash.dismissed = false; // 行頭の `/` が消えた＝次に `/` を打てばまた開く
        } else if self.slash.input == SlashInput::Inactive {
            // `/` を打ち始めた: レシピを足した直後でも出るよう、古ければ読み直す（O16）。
            self.refresh_recipes_if_stale(cx);
        }
        self.slash.selected = 0;
        self.slash.input = input;
        cx.notify();
    }

    /// アクティブスレッドの `/` 補完の候補。まだ届いていなければ同じ agent の在庫で代用する
    /// （Chat は除く＝チャットごとにフォルダが違い、一覧も違いうる）。後ろにレシピ（O16）を足す。
    fn slash_commands(&self) -> Vec<acp_client::SlashCommand> {
        let Some(thread) = self.threads.get(self.active) else {
            return Vec::new();
        };
        let agent_commands: &[acp_client::SlashCommand] =
            if !thread.commands.is_empty() || self.chat_mode {
                &thread.commands
            } else {
                self.harness_stock
                    .get(&thread.agent)
                    .map(|stock| stock.commands.as_slice())
                    .unwrap_or(&[])
            };
        let fork = (!self.chat_mode && thread.seat.is_none()).then(|| acp_client::SlashCommand {
            name: FORK_COMMAND.to_string(),
            description: i18n::t!("agent.fork_command_description"),
            hint: Some(i18n::t!("agent.fork_command_hint")),
        });
        // `/fork` は necoder が自分で処理するので、エージェントの同名のコマンドは隠す。
        agent_commands
            .iter()
            .filter(|command| command.name != FORK_COMMAND)
            .cloned()
            .chain(fork)
            .chain(self.recipe_commands())
            .collect()
    }

    /// いま `/` 補完に出す候補（[`Self::slash_commands`] の添字・並び順）。出さない時は空
    /// （コマンド名を打っていない・Esc で閉じた・1 件も当たらない）。
    fn slash_popup_items(&self) -> Vec<usize> {
        let SlashInput::Query(query) = &self.slash.input else {
            return Vec::new();
        };
        if self.slash.dismissed {
            return Vec::new();
        }
        slash_matches(&self.slash_commands(), query)
    }

    /// `/` 補完が開いている間の ↑↓ / Enter・Tab / Esc。composer の Editor アクション（MoveUp /
    /// MoveDown / Newline / TabIndent / Cancel）を capture で先取りする。開いていない時・IME 変換中は
    /// 何もしない＝アクションはそのまま composer へ流れる（変換確定の Enter を奪わない）。
    fn on_slash_key(&mut self, key: CompletionKey, cx: &mut Context<Self>) {
        if self.composer.read(cx).has_marked_text() {
            return;
        }
        let items = self.slash_popup_items();
        if items.is_empty() {
            return;
        }
        cx.stop_propagation();
        let selected = self.slash.selected.min(items.len() - 1);
        match key {
            CompletionKey::Up => self.slash.selected = (selected + items.len() - 1) % items.len(),
            CompletionKey::Down => self.slash.selected = (selected + 1) % items.len(),
            CompletionKey::Accept => self.accept_slash_command(items[selected], cx),
            CompletionKey::Dismiss => self.slash.dismissed = true,
        }
        cx.notify();
    }

    /// 補完が開いている間の ↑↓ / Enter・Tab / Esc。`@` を先に見る（`/review @src` の最中は
    /// `/` 補完は閉じている＝両方が同時に開くことは無い）。
    fn on_completion_key(&mut self, key: CompletionKey, cx: &mut Context<Self>) {
        if !self.on_mention_key(key, cx) {
            self.on_slash_key(key, cx);
        }
    }

    /// composer の本文とキャレットから `@` 補完の局面を読み直す（composer の notify ごと）。
    fn refresh_mention_state(&mut self, cx: &mut Context<Self>) {
        let word = {
            let composer = self.composer.read(cx);
            // @語は改行をまたがない。長い下書きでも現在行だけを読み、
            // 打鍵・キャレット点滅のたびに先頭からの全文を複製しない。
            let buffer = composer.buffer();
            let head = buffer
                .selections()
                .first()
                .map_or(0, |selection| selection.head);
            let snapshot = buffer.snapshot();
            let point = snapshot.byte_to_point(head);
            let line = snapshot.line_text(point.row);
            let column = point.column.min(line.len());
            mention_query_at(&line[..column], &line[column..])
                .map(|(start, query)| (head - point.column + start, query))
        };
        if word == self.mention.word {
            return;
        }
        // Esc で閉じた `@` から離れたら（消した・別の語へ移った）、次の `@` ではまた開く。
        if word.as_ref().map(|(start, _)| *start) != self.mention.dismissed_at {
            self.mention.dismissed_at = None;
        }
        self.mention.candidates = word
            .as_ref()
            .map(|(_, query)| file_candidates(&self.context_files, query, MENTION_POPUP_ROWS))
            .unwrap_or_default();
        self.mention.word = word;
        self.mention.selected = 0;
        cx.notify();
    }

    /// `@` 補完が開いている間のキー。開いていない時・IME 変換中は false（`/` 補完と composer へ流す）。
    fn on_mention_key(&mut self, key: CompletionKey, cx: &mut Context<Self>) -> bool {
        if !self.mention.open() || self.composer.read(cx).has_marked_text() {
            return false;
        }
        cx.stop_propagation();
        let count = self.mention.candidates.len();
        let selected = self.mention.selected.min(count - 1);
        match key {
            CompletionKey::Up => self.mention.selected = (selected + count - 1) % count,
            CompletionKey::Down => self.mention.selected = (selected + 1) % count,
            CompletionKey::Accept => self.accept_mention(selected, cx),
            CompletionKey::Dismiss => {
                self.mention.dismissed_at = self.mention.word.as_ref().map(|(start, _)| *start)
            }
        }
        cx.notify();
        true
    }

    /// 候補 `index` で `@語` を置き換える（本文に `@パス ` が入る＝その 1 通だけに付く参照。
    /// ＋context のチップは外すまで毎回付く）。
    fn accept_mention(&mut self, index: usize, cx: &mut Context<Self>) {
        let (Some((start, _)), Some(path)) = (
            self.mention.word.clone(),
            self.mention.candidates.get(index).cloned(),
        ) else {
            return;
        };
        let before = self.composer.read(cx).text_before_caret(usize::MAX);
        let Some(prefix) = before.get(..start) else {
            return;
        };
        let insertion = mention_insertion(prefix.chars().next_back(), &path);
        let caret = before.len();
        // 1 回の編集で置き換える＝⌘Z で打っていた `@語` に戻せる。
        self.composer.update(cx, |composer, cx| {
            composer.replace_ranges(&[start..caret], &insertion, cx)
        });
        self.mention.selected = 0;
    }

    /// 候補を composer へ入れる（`/name ` に置き換え・キャレットは末尾＝引数を続けて打てる）。
    fn accept_slash_command(&mut self, command_index: usize, cx: &mut Context<Self>) {
        let Some(name) = self
            .slash_commands()
            .get(command_index)
            .map(|command| command.name.clone())
        else {
            return;
        };
        // レシピ（O16）は本文をそのまま入れる（送らない・人が確かめて ⌘⏎）。
        let text = self
            .recipe_body(&name)
            .unwrap_or_else(|| slash_insertion(&name));
        // 1 回の編集で置き換える＝⌘Z で打っていた `/co` に戻せる。
        self.composer
            .update(cx, |composer, cx| composer.replace_all_text(&text, cx));
        self.slash.selected = 0;
    }

    /// 文脈の圧縮（`/compact`）をエージェントへ依頼する（Claude Code の slash コマンドを turn として送る）。
    /// 実行中はキューの末尾へ積み、ターン完了後に送る（composer の送信と同じ作法・二重には積まない）。
    /// トークンメーター横のボタンから呼ぶ。
    fn compact_context(&mut self, cx: &mut Context<Self>) {
        let queued = {
            let Some(thread) = self.threads.get_mut(self.active) else {
                return;
            };
            if !thread.can_compact() {
                return;
            }
            if !thread.running {
                false
            } else {
                if !thread
                    .queued_prompts
                    .iter()
                    .any(|prompt| prompt == "/compact")
                {
                    thread.queued_prompts.push("/compact".to_string());
                }
                true
            }
        };
        if queued {
            cx.notify();
            return;
        }
        self.send_prompt_text("/compact".to_string(), cx);
    }

    /// 名前でスレッドの位置を引く（作らない・アクティブ化しない）。
    pub fn thread_index_named(&self, name: &str) -> Option<usize> {
        self.threads
            .iter()
            .position(|thread| thread.name.as_ref() == name)
    }

    /// スレッドの前置き（Captain の役割・現況表など）。人の発話にも necoder の知らせにも毎回付けて送り
    /// （slash コマンドには付けない）、transcript には出さない。送る本文では `<necoder-context>` で囲む
    /// （再生された会話から外せるように・`auto_prompt.rs`）。
    pub fn set_prompt_context(&mut self, thread: usize, context: String) {
        if let Some(thread) = self.threads.get(thread) {
            self.prompt_context.insert(thread.id.to_string(), context);
        }
    }

    /// prompt テキストをアクティブスレッドへ積み、常駐 ACP セッションへ送る（composer 非依存）。
    /// 開発時の自動プローブ（`NECODER_ACP_PROBE`）からも使う。
    pub fn send_prompt_text(&mut self, prompt: String, cx: &mut Context<Self>) {
        self.send_prompt_entry(self.active, prompt, None, cx);
    }

    /// 表示中のタブを切り替えずに、指定のスレッドへ**人間の発話として**送る（変更レビューの注記など）。
    /// composer の送信（[`Self::submit`]）と同じく `HumanSend` を出し、transcript には User として残る。
    /// 生成中（Working / Blocked）ならそのスレッドの送信待ちに積み、ターン完了で流す。
    /// スレッドが無ければ `false`。
    pub fn send_user_prompt_to(
        &mut self,
        thread_index: usize,
        prompt: String,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(thread) = self.threads.get_mut(thread_index) else {
            return false;
        };
        cx.emit(PanelEvent::HumanSend {
            thread: thread.name.clone(),
            text: prompt.clone(),
        });
        if thread.running {
            thread.queued_prompts.push(prompt);
            cx.notify();
            return true;
        }
        self.send_prompt_entry(thread_index, prompt, None, cx);
        true
    }

    /// 1 通の送信の中身を組む（普通の送信と、送信待ちからの差し込みで同じ物）。`auto` = necoder の
    /// 知らせ（[`Self::send_auto_prompt_to`]）。`None` は人の発話。
    fn compose_prompt(
        &self,
        thread_index: usize,
        prompt: &str,
        auto: Option<&auto_prompt::AutoPrompt>,
    ) -> ComposedPrompt {
        // slash コマンド（`/clear` `/compact` 等）は**本文 1 ブロックだけ**で送る。エージェントに
        // よってコマンドとして読むブロックが違い（Claude は末尾・Codex は先頭）、添付や画像を
        // 1 つでも足すとどちらかで効かない（`acp_client::prompt_blocks` の説明）。スレッドの
        // context（Captain の役割・現況表）・`@path` の添付・画像は付けない。添付は外さずに残す＝
        // 次の通常の送信に付く（毎ターン送る設計はそのまま）。necoder の知らせは印で始まるので
        // コマンドにはならない。
        let is_slash_command = auto.is_none() && is_slash_command(prompt);
        let thread = self.threads.get(thread_index).filter(|_| !is_slash_command);
        // 添付のうち**画像**は中身を ACP の image ブロックで送る（貼り付けたスクリーンショット・
        // ドロップした画像）。読めなかった物・大きすぎる物はパスの添付として残す。
        let (images, image_paths) = thread
            .map(|thread| load_prompt_images(&thread.context, self.dest_cwd.as_deref()))
            .unwrap_or_default();
        // それ以外の添付は prompt 先頭へ `@path` として付ける（表示は素の prompt のまま）。
        let mut context_prefix: String = thread
            .map(|thread| {
                thread
                    .context
                    .iter()
                    .filter(|path| !image_paths.contains(path))
                    .map(|path| format!("{}\n", mention_token(path)))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(context) = thread.and_then(|thread| self.prompt_context.get(thread.id.as_str()))
        {
            context_prefix.push_str(&auto_prompt::wrap_prompt_context(context));
        }
        // `!` で人が走らせたコマンドの結果（#37）は、次の通常の送信に 1 回だけ添える（本文の直前）。
        // この会話の持ち主の文脈なので、composer 以外の入口（キュー・Captain の台帳など）から来た
        // 送信にも添える。slash コマンドには添えない（本文 1 ブロックの約束・次の通常の送信まで残す）。
        let shell_attachment =
            thread.and_then(|thread| shell::pending_shell_attachment(&thread.entries));
        if let Some((block, _)) = &shell_attachment {
            context_prefix.push_str(block);
        }
        // 「新しいセッションで続ける」の前置き（O15）は、次の通常の送信の頭に 1 回だけ付ける
        // （表示は人の本文のまま）。送れたら捨てる。
        let handoff = thread.and_then(|thread| thread.handoff_preamble.as_deref());
        if let Some(preamble) = handoff {
            context_prefix.insert_str(0, &format!("{preamble}\n\n"));
        }
        // necoder の知らせは印で囲んで送る（再生された会話でも人の発話と見分けられる・`auto_prompt.rs`）。
        let body = auto
            .map(auto_prompt::AutoPrompt::wire)
            .unwrap_or_else(|| prompt.to_string());
        let text = if context_prefix.is_empty() {
            body
        } else {
            format!("{context_prefix}\n{body}")
        };
        ComposedPrompt {
            text,
            images,
            image_paths,
            shell_delivered: shell_attachment.map(|(_, delivered)| delivered),
            handoff: handoff.is_some(),
        }
    }

    /// `auto_source` = necoder の知らせの出所（[`Self::send_auto_prompt_to`]）。`None` は人の発話。
    fn send_prompt_entry(
        &mut self,
        thread_index: usize,
        prompt: String,
        auto_source: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let auto = auto_source.map(|source| auto_prompt::AutoPrompt::now(source, prompt.clone()));
        let slash_command = auto.is_none() && is_slash_command(&prompt);
        let ComposedPrompt {
            text: full_prompt,
            images,
            image_paths,
            mut shell_delivered,
            handoff,
        } = self.compose_prompt(thread_index, &prompt, auto.as_ref());
        // ログイン待ちの間、エージェントは送信に `AuthRequired` で答える。預かるとそれが見えなくなる。
        let awaiting_login = self
            .threads
            .get(thread_index)
            .is_some_and(|thread| thread.auth_required);
        if let Some(thread) = self.threads.get_mut(thread_index) {
            let human = auto.is_none();
            thread.entries.push(match auto {
                Some(auto) => Entry::AutoPrompt(auto),
                None => Entry::User(user_entry_text(&prompt, &image_paths)),
            });
            // 画像は**その 1 通だけ**に添える（パスの添付と違って毎ターン送り直すと重い）。
            thread.context.retain(|path| !image_paths.contains(path));
            thread.running = true;
            thread.auth_required = false; // 送信＝再接続（同じセッションへ送る。adapter 側で resume）
            thread.done = None; // 新しいターン開始＝直前の「完了・未確認」ラッチは消す
            thread.tier2 = None; // ✳ 要約は前ターンの文＝新ターンでは古い（P4）
            thread.turn_started_at = Some(std::time::Instant::now()); // 経過秒の起点
            thread.last_active_at_ms = now_unix_ms();
            // 「最終いつ入力したか」（M14）と「頼んだこと」は人の発話だけで決める（necoder の知らせは
            // 人が頼んだことではない）。頼んだことは**エージェントに渡す原文ではなく人間が書いた本文**を
            // 残す（`@path` の context 接頭辞を混ぜない＝サイドバーで読めるのは自分の言葉だけ）。
            if human {
                thread.last_input_at_ms = Some(now_unix_ms());
                thread.last_prompt = Some(SharedString::from(prompt.clone()));
            }
            thread.session_used = true; // 先張りの「畳んでよい」対象から外れる
        }
        self.sync_running_registry(cx); // ⌘O ダッシュボードの「実行中」を即時反映（M12-12）
        cx.notify();

        // 宛先の cwd が要る。Chat はプロジェクトではなく**チャットごとのフォルダ**で、最初の送信で
        // 名前が決まる（`docs/CHAT.md` §2.3）。一覧にすぐ出るよう、この時点で 1 度永続化する。
        let cwd = if self.chat_mode {
            match self.ensure_chat_dir(thread_index, &prompt, cx) {
                Ok(dir) => {
                    self.persist_thread(thread_index);
                    self.refresh_chat_rows(cx);
                    dir
                }
                Err(message) => {
                    self.fail_turn(thread_index, &message, cx);
                    return;
                }
            }
        } else {
            let Some(cwd) = self.dest_cwd.clone() else {
                self.fail_turn(thread_index, &i18n::t!("agent.err_no_project"), cx);
                return;
            };
            cwd
        };
        if let Some(thread) = self.threads.get(thread_index) {
            cx.emit(PanelEvent::TurnStarted {
                thread: thread.name.clone(),
                color: thread.color,
            });
        }
        // 席を付けた / 外した後のセッションは、前の作り方（モード・MCP）のまま。立て直して決まりを
        // 効かせる（会話は `session/load` で引き継ぐ・FLEET-V2 §5.8-6）。
        if let Some(thread) = self.threads.get_mut(thread_index) {
            if thread.command_tx.is_some() && thread.seat.is_some() != thread.session_seated {
                thread.command_tx = None;
                thread.session_serial = 0;
            }
        }
        // セッション未起動なら遅延起動（初回のみプロセスを立てる。以後は常駐＝文脈が続く）。
        let has_session = self
            .threads
            .get(thread_index)
            .is_some_and(|thread| thread.command_tx.is_some());
        if !has_session {
            match self.start_session(thread_index, cwd, cx) {
                Ok((command_tx, serial, usage_key)) => {
                    if let Some(thread) = self.threads.get_mut(thread_index) {
                        thread.command_tx = Some(command_tx);
                        thread.session_serial = serial;
                        thread.usage_key = Some(usage_key);
                        thread.session_lost = false;
                        thread.session_seated = thread.seat.is_some();
                        // ログインの方式はエージェントごと（替えたら前の物を見せない・開けば届き直す）。
                        thread.auth_choices.clear();
                        thread.auth_login = None;
                        thread.auth_detail = None;
                        thread.auth_resend = false;
                    }
                }
                Err(message) => {
                    self.fail_turn(thread_index, &message, cx);
                    return;
                }
            }
        }
        // prompt を送信。送信路が死んでいたらセッションを畳んで報告。
        let command = if images.is_empty() {
            SessionCommand::Prompt(full_prompt)
        } else {
            SessionCommand::PromptWithImages {
                text: full_prompt,
                images,
            }
        };
        // fork が開くまで送信を預かる（抜粋を付けるかは結果で決まる）。
        let alive = match self.threads.get_mut(thread_index) {
            Some(thread) => match (thread.fork.as_mut(), thread.command_tx.as_ref()) {
                (Some(fork), Some(_)) if !awaiting_login => {
                    fork.held = Some(HeldPrompt {
                        command,
                        takes_preamble: !slash_command,
                        shell_delivered: shell_delivered.take(),
                    });
                    true
                }
                (_, Some(command_tx)) => command_tx.unbounded_send(command).is_ok(),
                (_, None) => false,
            },
            None => false,
        };
        if !alive {
            if let Some(thread) = self.threads.get_mut(thread_index) {
                thread.command_tx = None;
            }
            self.fail_turn(thread_index, &i18n::t!("agent.err_session_lost"), cx);
        } else if let Some(thread) = self.threads.get_mut(thread_index) {
            if handoff {
                thread.handoff_preamble = None;
            }
            // 添えたシェルの結果は渡し済み（次の送信には添えない）。
            if let Some(delivered) = &shell_delivered {
                shell::mark_shell_runs_delivered(&mut thread.entries, delivered);
            }
        }
    }

    /// スレッドの**安定 id** から現在の位置（index）を引く。タブは D&D 並べ替え（[`Self::move_thread`]）
    /// や クローズ（[`Self::remove_thread`]）で index が動くので、生成時の index を握る長寿命の非同期
    /// コールバック（セッションのイベントポンプ・生成物の書き戻し）は index を保持せず**毎回ここで引き直す**。
    /// 閉じられたスレッドには `None`＝そのイベントは捨てる（別タブへ誤配送しない）。
    fn thread_index_by_id(&self, id: &str) -> Option<usize> {
        self.threads.iter().position(|thread| thread.id == id)
    }

    /// このスレッドのエージェントが動く場所。Chat はチャットのフォルダ、それ以外は宛先プロジェクト。
    fn session_cwd(&self, thread_index: usize) -> Option<PathBuf> {
        if self.chat_mode {
            return self
                .threads
                .get(thread_index)
                .and_then(|thread| thread.chat.as_ref())
                .and_then(|chat| chat.dir.clone());
        }
        self.dest_cwd.clone()
    }

    /// 起動の直前に作業ディレクトリを用意する。Chat のフォルダは、エージェントが止まった時に空なら
    /// 片付けている（`tidy_chat_dir`）ので、**同じパスで**作り直す。送信の道は `ensure_chat_dir` で
    /// 作り直していたが、入力を始めた時の起こし直し・先張り・再開の道は素通りで、無いフォルダを cwd に
    /// spawn して ENOENT になり「node が無い」と見える失敗になっていた（2026-11-12）。
    pub(crate) fn prepare_session_cwd(&self, cwd: &Path) -> Result<(), String> {
        if !self.chat_mode {
            return Ok(());
        }
        chat_core::folder::ensure(cwd)
            .map_err(|error| i18n::t!("chat.err_folder", "message" => &error.to_string()))
    }

    /// スレッド用の常駐 ACP セッションを起動する。バックグラウンドで `run_session` を回し、
    /// フォアグラウンドで受信イベントを [`Self::on_event`] に適用する。送信ハンドル・通し番号・
    /// 使用量の鍵（起動した宛先と env で決まる・R08）を返す。呼び手は鍵をスレッドに持たせる
    /// （広告の在庫の鍵 [`Thread::stock_key`] はここで持たせる）。
    /// 起動できなければ理由の文（組み込みは「見つかりません」・足したエージェントは原因・接続を渡せない）。
    fn start_session(
        &mut self,
        thread_index: usize,
        cwd: PathBuf,
        cx: &mut Context<Self>,
    ) -> Result<(mpsc::UnboundedSender<SessionCommand>, u64, usage::UsageKey), String> {
        // セッションの通し番号。ポンプ終了の後始末（`session_ended`）が「今のセッション」の
        // ものかを照合する。畳んだ直後に立て直した新セッションを、古いポンプが巻き込まないため。
        static SESSION_SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let serial = SESSION_SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        // スレッドが選んでいるエージェント（Claude / Codex / …）の起動コマンドを解決。
        let agent_label = self
            .threads
            .get(thread_index)
            .map(|thread| thread.agent.clone())
            .unwrap_or_else(|| default_agent_name(cx));
        // このセッションの配送先は**位置ではなく安定 id で追う**。タブは並べ替え/クローズで index が
        // 動くので、生成時の thread_index を握ると走行中セッションのイベント（特に `TurnEnded {
        // Interrupted }`）が今その位置に居る別タブへ着弾する（＝「他を中断したら別タブも中断」の正体）。
        let thread_id = self
            .threads
            .get(thread_index)
            .map(|thread| thread.id.clone())
            .unwrap_or_default();
        let host = self.dest_host.clone();
        self.prepare_session_cwd(&cwd)?;
        // 組み込み・設定で足したエージェント（H1）のどちらも、今の設定の一覧から引く。
        let agent = settings::agent_by_label(cx, &agent_label)
            .ok_or_else(|| i18n::t!("agent.err_no_acp"))?;
        // 使わないにしたエージェントは起こさない（O16）。新しいスレッド・IPC・Captain・先張りの
        // どの道から来てもここを通る。全部オフなら「1 つも無い」、そうでなければピルで選び直せる旨。
        if !settings::get(cx).agent_enabled(agent.id()) {
            return Err(if settings::default_agent(cx).is_none() {
                i18n::t!("agent.err_no_agent_enabled")
            } else {
                i18n::t!("agent.err_agent_turned_off", "agent" => agent.label())
            });
        }
        // 起動方法は **設定 → 公開レジストリ → 組み込みカタログ** の順で決める。
        // レジストリはキャッシュを読むだけ（ここは UI thread・ネットワークへは行かない）。
        let agent_override = agent_server_override(agent.id(), cx);
        // 接続（issue #38 H3）: 設定で選んだ接続を、渡し方の分かるエージェントにだけ渡す。**リモート
        // （SSH 先で起こすエージェント）には渡さない**（キーを手元の外へ出さない）— そのエージェント自身の
        // ログインで動くので、一度だけ知らせる。渡せない接続を選んでいたら起こさない（黙って自分の
        // ログインで走らせない＝別の契約に請求させない）。
        let mut connection_notice = None;
        let connection = match settings::agent_connection_in(cx, agent.id()) {
            Some(connection) if host.is_remote() => {
                if self.remote_connection_noted.insert(agent_label.clone()) {
                    connection_notice = Some(i18n::t!(
                        "agent.connection_remote_skipped",
                        "connection" => &connection.name
                    ));
                }
                None
            }
            Some(connection) => {
                let harness = acp_client::connections::Harness::of(&agent).ok_or_else(|| {
                    i18n::t!(
                        "agent.connection_unsupported",
                        "agent" => agent.label(),
                        "connection" => &connection.name
                    )
                })?;
                harness.accepts(&connection).map_err(|refusal| {
                    i18n::t!(
                        "agent.connection_refused",
                        "connection" => &connection.name,
                        "reason" => settings::refusal_text(refusal)
                    )
                })?;
                Some((connection, harness))
            }
            None => None,
        };
        // このセッションの使用量の鍵は、起動に渡すのと同じ宛先と env と接続から今決める（R08。後で
        // 設定を変えても、このセッションの知らせは立てた時の鍵へ重ねる）。
        let usage_key = usage::UsageKey::with_override(
            agent_label.clone(),
            self.dest_host_label.clone(),
            agent_override.as_ref(),
        )
        .with_connection(connection.as_ref().map(|(connection, _)| connection));
        // 広告の在庫の鍵（issue #38 H3）: 使用量の鍵 + ログインの指紋（手元のファイルを見る。SSH 先は 0）。
        let login = if host.is_remote() {
            0
        } else {
            let env = agent_override
                .as_ref()
                .map(|agent_override| agent_override.env.clone())
                .unwrap_or_default();
            acp_client::connections::login_fingerprint(agent.id(), &env)
        };
        let stock_key = StockKey {
            usage: usage_key.clone(),
            login,
        };
        let registry = acp_client::registry::load_cached();
        // レジストリから足した binary をまだ置いていなければ、背景で落として検証・展開してから起こす
        // （H2-b・UI スレッドでダウンロードを待たない）。落としている間は transcript に 1 行出す。
        let deploying = agent
            .needs_deploy(host.as_ref(), registry.as_ref())
            .then(|| {
                let version = registry
                    .as_ref()
                    .and_then(|registry| registry.agent(agent.id()))
                    .map(|entry| entry.version.clone())
                    .unwrap_or_default();
                i18n::t!("agent.deploying", "agent" => agent.label(), "version" => version)
            });
        // local はここで解決する（PATH 探索だけ・一瞬）。remote は `command -v` を SSH 越しに
        // 流す＝往復なので、下の背景タスクの中で解決する（UI スレッドで再接続を待たない）。
        let command = if host.is_remote() || deploying.is_some() {
            None
        } else {
            // 組み込みの local は探索が失敗しない（`Ok(None)` = 導入されていない）。足したエージェントは
            // 起動できない理由（node が要る・レジストリに無い等）を `Err` で返すので、その文を出す。
            match agent.resolve_command_on(
                host.as_ref(),
                cwd.clone(),
                agent_override.as_ref(),
                registry.as_ref(),
            ) {
                Ok(Some(command)) => Some(command),
                Ok(None) => return Err(i18n::t!("agent.err_no_acp")),
                Err(error) => return Err(launch_error_text(&error)),
            }
        };
        let no_acp = i18n::t!("agent.err_no_acp");
        // スレッドの希望（sticky/前タブのモード・モデル・思考量）を起動時に渡す＝初回 prompt 前に
        // 適用される。UI からの後追い SetMode / SetConfig だと Prompt に先を越され（ターン中は
        // deferred）、初回ターンが既定モード・既定モデルで走る（ピルは Opus なのに応答は Fable、の正体）。
        // 有効な MCP サーバ（設定 + 他ツールからの発見）。**ACP では渡さない限りエージェントから
        // 1 つも見えない** — Codex CLI 等に登録しただけでは necoder のスレッドからは使えない。
        // 設定画面が並べているのと同じ解決結果を渡す（画面と実際が食い違わない）。
        let mcp_servers = settings::mcp_servers(cx);
        let bypass_by_default = settings::bypass_permissions_by_default(cx);
        let preferences = self
            .threads
            .get(thread_index)
            .map(|thread| acp_client::SessionPreferences {
                login_prompt: true,
                // 希望の無いスレッドは、権限の既定（O16）が「聞かずに進める」なら、この agent の在庫に
                // ある「聞かない」モードで始める（在庫が無い初回は広告を受けた時に合わせる）。
                mode: Some(thread.permission_mode.to_string())
                    .filter(|mode| !mode.is_empty())
                    .or_else(|| {
                        let wanted = bypass_by_default && thread.chat.is_none();
                        let stock = self.catalog.get(&stock_key).filter(|_| wanted)?;
                        bypass_mode_among(&stock.modes).map(|mode| mode.to_string())
                    }),
                model: Some(thread.model.to_string()).filter(|model| !model.is_empty()),
                effort: Some(thread.effort.to_string()).filter(|effort| !effort.is_empty()),
                // Fast mode 等の覚えた値（モデルの後に合わせる・広告に無い物は送られない）。
                options: thread
                    .options
                    .iter()
                    .map(|(config_id, stored)| (config_id.clone(), stored.clone()))
                    .collect(),
                // 前回のセッション id。エージェントが loadSession を広告していれば会話を引き継ぐ。
                resume: thread.acp_session_id.clone(),
                fork: thread.fork.as_ref().map(|fork| fork.source.clone()),
                mcp_servers,
                preset: acp_client::preset::SessionPreset::default(),
                // エージェント側の過去の会話を開いた直後だけ、再生された履歴を受け取る（O15）。
                replay_history: thread.replay_pending,
                // 接続はキーチェーンからキーを読んでから、下の背景で載せる。
                connection: None,
            })
            .unwrap_or_default();
        // claude.ai のコネクタを読み込まない設定なら、エージェントのプロセスへそう伝える
        // （`settings.claude_ai_connectors`。Chat は `chat.connectors` で別に決める＝下の `chat_session_preferences`）。
        let mut preferences = preferences;
        if !settings::get(cx).claude_ai_connectors {
            preferences.preset.env.insert(
                "ENABLE_CLAUDEAI_MCP_SERVERS".to_string(),
                "false".to_string(),
            );
        } else {
            // オフにしたサービスとブロックした道具はモデルから隠す。`_meta.claudeCode` なので
            // 他のエージェントは読まない。何も無ければ `_meta` は増えない。
            preferences.preset.disallowed_tools =
                settings_core::connector_disallowed_tools(&settings::get(cx).connectors);
        }
        // Chat のスレッドはセッションの作り方が違う（プリセット・チャットの権限モード・コネクタのスイッチ）。
        let preferences = self.chat_session_preferences(thread_index, preferences, cx);
        // 席のスレッドは権限モードと MCP を席の決まりで上書きする（FLEET-V2 §5.8）。
        let preferences = self.seat_session_preferences(thread_index, preferences, cx);
        let (command_tx, prompt_rx) = mpsc::unbounded::<SessionCommand>();
        let (event_tx, mut event_rx) = mpsc::unbounded::<AgentEvent>();
        let error_tx = event_tx.clone();
        // 接続のキーはキーチェーンにある。有無はここで**中身を読まずに**確かめる（許可のダイアログを
        // 出さない）— 無ければ起こさない＝先張りは黙り、送信なら理由が出る。中身を読むのは下の背景で
        // （許可のダイアログで UI を止めない）。
        let secrets = connection.is_some().then(|| settings::secret_store(cx));
        let missing_key = connection.as_ref().map(|(connection, _)| {
            i18n::t!(
                "agent.connection_refused",
                "connection" => &connection.name,
                "reason" => settings::refusal_text(acp_client::connections::Refusal::MissingKey)
            )
        });
        if let (Some((connection, _)), Some(secrets)) = (&connection, &secrets) {
            if connection.needs_key() {
                match secrets.contains(&connection.id) {
                    Ok(true) => {}
                    Ok(false) => return Err(missing_key.clone().unwrap_or_default()),
                    Err(error) => {
                        return Err(i18n::t!(
                            "agent.connection_key_unreadable",
                            "connection" => &connection.name,
                            "reason" => format!("{error:#}")
                        ))
                    }
                }
            }
        }
        self.login_fingerprints.insert(usage_key.clone(), login);
        if let Some(thread) = self.threads.get_mut(thread_index) {
            thread.stock_key = Some(stock_key);
        }

        cx.background_executor()
            .spawn(async move {
                if let Some(notice) = connection_notice {
                    error_tx.unbounded_send(AgentEvent::Notice(notice)).ok();
                }
                let mut preferences = preferences;
                if let (Some((connection, harness)), Some(secrets)) = (connection, secrets) {
                    let key = match secrets.get(&connection.id) {
                        Ok(key) => key,
                        Err(error) => {
                            let message = i18n::t!(
                                "agent.connection_key_unreadable",
                                "connection" => &connection.name,
                                "reason" => format!("{error:#}")
                            );
                            error_tx.unbounded_send(AgentEvent::Failed(message)).ok();
                            return;
                        }
                    };
                    match harness.launch(&connection, key.as_deref()) {
                        Ok(launch) => preferences.connection = Some(launch),
                        Err(_) => {
                            error_tx
                                .unbounded_send(AgentEvent::Failed(missing_key.unwrap_or_default()))
                                .ok();
                            return;
                        }
                    }
                }
                let command = match (command, deploying) {
                    (Some(command), _) => command,
                    (None, Some(deploying)) => {
                        error_tx.unbounded_send(AgentEvent::Notice(deploying)).ok();
                        match agent.deploy_command(cwd, registry.as_ref()) {
                            Ok((command, outcome)) => {
                                for note in deploy_notes(&outcome) {
                                    error_tx.unbounded_send(AgentEvent::Notice(note)).ok();
                                }
                                command
                            }
                            Err(error) => {
                                error_tx
                                    .unbounded_send(AgentEvent::Failed(launch_error_text(&error)))
                                    .ok();
                                return;
                            }
                        }
                    }
                    (None, None) => match agent.resolve_command_on(
                        host.as_ref(),
                        cwd,
                        agent_override.as_ref(),
                        registry.as_ref(),
                    ) {
                        Ok(Some(command)) => command,
                        // 探せたが無い＝本当に導入されていない。
                        Ok(None) => {
                            error_tx.unbounded_send(AgentEvent::Failed(no_acp)).ok();
                            return;
                        }
                        // 探せなかった（SSH 再接続の失敗など）・足したエージェントを起動できない。
                        // 「見つかりません」と言わず原因を出す。
                        Err(error) => {
                            error_tx
                                .unbounded_send(AgentEvent::Failed(launch_error_text(&error)))
                                .ok();
                            return;
                        }
                    },
                };
                if let Err(error) =
                    acp_client::run_session_on(host, command, preferences, prompt_rx, event_tx)
                        .await
                {
                    error_tx
                        .unbounded_send(AgentEvent::Failed(session_error_text(&error)))
                        .ok();
                }
            })
            .detach();

        cx.spawn(async move |panel, cx| {
            while let Some(event) = event_rx.next().await {
                // 生成時の index ではなく、id で**現在位置**を引き直して配送する（並べ替え/クローズ耐性）。
                // スレッドが閉じられていればイベントは捨てる（誤ったタブへ書かない）。
                // **今のセッションの物だけ**届ける（`session_serial` の照合）。エージェントを選び替えた・
                // 畳んだ後も、前のプロセスは落ちるまでの間に広告や開始の知らせを送ってくる。届けると
                // Codex に替えたピルへ Claude のモデル一覧が上書きされ、前の id のせいで「引き継げません
                // でした」が出る（2026-10-21・選んだ直後の先張りを撮って見つけた）。
                let delivered = panel.update(cx, |panel, cx| {
                    panel.deliver_session_event(&thread_id, serial, event, cx);
                });
                if delivered.is_err() {
                    return; // パネル破棄済み（ウィンドウを閉じた等）＝後始末も不要
                }
            }
            // **安全網**: チャネルが閉じた＝セッションが終わった。終端イベント（TurnEnded/Failed）
            // が来ないまま終わる経路（エージェントのプロセスが正常終了・stdout が閉じた 等）が
            // あり、そのままだと `running` が落ちず永久に「稼働中」になる（M14 の実バグ）。
            // 終端が来ていれば `abandon_turn` は running=false を見て何もしない。
            panel
                .update(cx, |panel, cx| panel.session_ended(&thread_id, serial, cx))
                .ok();
        })
        .detach();

        Ok((command_tx, serial, usage_key))
    }

    /// セッション `serial` の知らせを、そのスレッドが**今も同じセッションを使っている時だけ**届ける。
    ///
    /// エージェントを選び替えた・先張りを畳んだ後も、前のプロセスは落ちるまでの間に知らせを送ってくる。
    /// 届けると前のエージェントの広告（モデル一覧）と会話 ID が今のスレッドを上書きし、前のプロセスの
    /// 「起動直後に終了」が今のターンを失敗で閉じる（2026-11-02・Claude から Codex へ替えたスレッドに
    /// Claude の ID とモデル「opus」が残り、送信が「終了コード 0」で失敗した）。閉じたスレッドの分は捨てる。
    fn deliver_session_event(
        &mut self,
        thread_id: &str,
        serial: u64,
        event: AgentEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.thread_index_by_id(thread_id) else {
            return;
        };
        if self
            .threads
            .get(index)
            .is_some_and(|thread| thread.session_serial == serial)
        {
            self.on_event(index, event, cx);
        }
    }

    /// `run_session` の [`AgentEvent`] を transcript へ逐次反映する（ストリーミングの心臓部）。
    /// 増分テキストは直前の同種エントリへ連結（新ターンは先頭に User があるので自然に区切れる）。
    fn on_event(&mut self, thread_index: usize, event: AgentEvent, cx: &mut Context<Self>) {
        let active = self.active;
        let panel_visibly_active = self.is_visibly_active();
        // reduce motion では reveal を仕切り直さず即全開示（reset で 0 に落として一瞬空にしない）。
        let animate_visible_stream =
            thread_index == active && panel_visibly_active && !cx.reduce_motion();
        let mut start_token_ticker = false;
        let mut celebrate_now = false;
        let mut logged_in = false;
        // 広告（モデル/思考量/モード）は agent 固有なので、受け取ったら在庫へ控えて他タブでも使う。
        // `thread` の借用が残っている間は self を触れないので、末尾でまとめて反映する。
        // 在庫の鍵はセッションを立てた時の鍵（[`Thread::stock_key`]・無ければ今の設定の鍵を末尾で引く）。
        let mut stocked_configs: Option<(Option<StockKey>, Vec<ConfigOption>)> = None;
        let mut stocked_modes: Option<(Option<StockKey>, Vec<(SharedString, SharedString)>)> = None;
        let mut stocked_commands: Option<(SharedString, Vec<acp_client::SlashCommand>)> = None;
        // レート制限の知らせ（O11）。鍵ごとの全体の置き場（Global）へ末尾で重ねる。鍵はスレッドが持つ
        // 「セッションを立てた時の鍵」（R08）。`None` = セッションを立てていない（今の宛先と設定で決める）。
        let mut rate_limits: Option<(Option<usage::UsageKey>, acp_client::usage::RateLimits)> =
            None;
        // 会話名を送ってきた agent（在庫に「自分で名付ける」と控える）と、付け替えた名前。
        let mut titled_by_agent: Option<SharedString> = None;
        let mut agent_renamed: Option<SharedString> = None;
        let mut ensure_reveal = false; // アクティブが Agent/Thinking をストリーム → タイプライタ稼働
        let mut reveal_reset = false; // 新しいストリームエントリ開始 → 先頭から打つ
        let mut stream_updated = false;
        // transport 断はスレッドの借用を取る前に別経路で畳む（送信路を捨てる・ターンを畳む・
        // バナーを立てる）。このあとイベントチャネルが閉じて `session_ended` も走るが、
        // そちらは通し番号で「同じセッション」のときだけ後始末する。
        if matches!(event, AgentEvent::SessionLost) {
            self.on_session_lost(thread_index, cx);
            return;
        }
        // 差し込みの結果は送信待ち・中断・フラッシュに触るので、スレッドの借用の外で捌く。
        if let AgentEvent::Steered { id, outcome } = event {
            self.on_steered(thread_index, id, outcome, cx);
            return;
        }
        let Some(thread) = self.threads.get_mut(thread_index) else {
            return;
        };
        let turn_finished = matches!(
            event,
            AgentEvent::TurnEnded { .. } | AgentEvent::Failed(_) | AgentEvent::AuthRequired { .. }
        );
        let turn_started = matches!(event, AgentEvent::TurnStarted);
        // ターンの外で働いた印（裏の作業の知らせや予約した起床で、エージェントが自分から動き直した分）。
        // 会話名やコマンド一覧のような、返事の後に遅れて届くだけの更新は入れない。
        let background_changed = matches!(event, AgentEvent::BackgroundWork(_));
        let worked_outside_turn = !thread.running
            && (background_changed
                || matches!(
                    event,
                    AgentEvent::AgentChunk(_)
                        | AgentEvent::ThoughtChunk(_)
                        | AgentEvent::ToolStarted(_)
                        | AgentEvent::ToolUpdated(_)
                        | AgentEvent::Plan(_)
                        | AgentEvent::PermissionRequest { .. }
                        | AgentEvent::ElicitationRequest { .. }
                ));
        // ターンの外で「いまは走っていない」と知らせてきた＝自分から動いて書いた本文は出そろっている。
        let quiet_outside_turn =
            !thread.running && matches!(&event, AgentEvent::BackgroundWork(work) if !work.running);
        // 自分から動いた走りが終わり、返事の終わりと同じに知らせる時は、その長さ（`background_work.rs`）。
        let own_run_ended = if thread.running {
            None
        } else {
            thread.own_runs.observe(&event, now_unix_ms())
        };
        if turn_finished {
            thread
                .own_runs
                .turn_ended(&thread.background, now_unix_ms());
        }
        // 完了音・バンザイは**正常完了時のみ**（中断＝拒否/キャンセルや失敗では祝わない）。
        let turn_succeeded = matches!(
            event,
            AgentEvent::TurnEnded {
                reason: TurnEnd::Completed
            }
        );
        // 終わり方（OS 通知の言い方・O12）。`turn_finished` の時だけ意味を持つ。
        let turn_outcome = match &event {
            AgentEvent::TurnEnded {
                reason: TurnEnd::Interrupted,
            } => TurnOutcome::Interrupted,
            AgentEvent::Failed(_) => TurnOutcome::Failed,
            _ => TurnOutcome::Completed,
        };
        let mut permission_waiting = matches!(event, AgentEvent::PermissionRequest { .. });
        let elicitation_waiting = matches!(event, AgentEvent::ElicitationRequest { .. });
        let mut files_touched: Option<(Vec<std::path::PathBuf>, Hsla)> = None;
        let mut session_id_changed = false;
        let resumed_session = matches!(event, AgentEvent::SessionStarted { resumed: true, .. });
        let session_started = matches!(event, AgentEvent::SessionStarted { .. });
        let mut history_replayed = false;
        let mut held_prompt_lost = false;
        let mut seat_violation: Option<(SharedString, String)> = None;
        match event {
            AgentEvent::SessionStarted {
                session_id,
                resumed,
                resumable,
                steerable,
            } => {
                thread.session_resumable = resumable;
                thread.steerable = steerable;
                // 前のセッションで応答を待っていた差し込みは、もう答えが来ない。送信待ちへ戻す。
                thread.requeue_pending_steer();
                // 開けた＝前に起動してすぐ終わった時のカードはもう要らない。
                thread.startup_exit = None;
                // 目標への操作は新しいセッションの広告で決め直す（届かなければ操作なし・O17）。
                thread.goal_actions.clear();
                // 再生を頼んだ起動はここで終わり（引き継げなかった時も下ろす＝次の起動では頼まない）。
                thread.replay_pending = false;
                // 起こしたばかりのセッション（先張りを含む）を、別スレッドの見回りが巻き込まないように。
                thread.last_active_at_ms = now_unix_ms();
                // 前のプロセスの裏の作業は、プロセスと一緒に終わっている。
                thread.background = Default::default();
                thread.own_runs = Default::default();
                // 引き継げたか/引き継げなかったかの一言。前回 id が無い新規スレッドは黙って始める。
                // 先張りだけで畳まれた白紙のスレッドも id を持つが、失う会話が無いので何も言わない。
                let had_previous = thread.acp_session_id.is_some() && !thread.entries.is_empty();
                let forked = thread.fork.is_some();
                if let Some(PendingFork { fallback, held, .. }) = thread.fork.take() {
                    let mut fallback = if resumed { None } else { fallback };
                    if !resumed {
                        thread.tokens_used = 0;
                        thread.tokens_shown = 0.0;
                    }
                    if let Some(mut held) = held {
                        let carried = if held.takes_preamble {
                            fallback.take()
                        } else {
                            None
                        };
                        if let Some(preamble) = &carried {
                            held.prepend(preamble);
                        }
                        let HeldPrompt {
                            command,
                            shell_delivered,
                            ..
                        } = held;
                        let sent = thread
                            .command_tx
                            .as_ref()
                            .is_some_and(|command_tx| command_tx.unbounded_send(command).is_ok());
                        if sent {
                            if let Some(delivered) = &shell_delivered {
                                shell::mark_shell_runs_delivered(&mut thread.entries, delivered);
                            }
                        } else {
                            held_prompt_lost = true;
                            fallback = carried.or(fallback);
                        }
                    }
                    if !resumed {
                        thread.handoff_preamble = fallback;
                    }
                }
                thread.session_note = if forked {
                    Some(SharedString::from(if resumed {
                        i18n::t!("agent.fork_note")
                    } else {
                        i18n::t!("agent.fork_failed")
                    }))
                } else if resumed {
                    Some(SharedString::from(i18n::t!("agent.session_resumed")))
                } else if had_previous {
                    Some(SharedString::from(i18n::t!("agent.session_fresh")))
                } else if thread.handoff_preamble.is_some() {
                    // 「新しいセッションで続ける」の一言は、前置きを送る（次のターン）まで残す（O15）。
                    thread.session_note.take()
                } else {
                    None
                };
                session_id_changed = thread.acp_session_id.as_deref() != Some(session_id.as_str());
                thread.acp_session_id = Some(session_id);
                thread.session_lost = false;
                // コストの基準（O11）: 新しい会話は 0 から数える。引き継いだ会話は前回の累計が基準で、
                // 再起動後の最初の再開なら台帳に残る最後の累計を使う。
                // fork した会話の累計コストは 0 から数え直す（claude-agent-acp で実測）。
                if !resumed || forked {
                    thread.usage.start_fresh();
                } else if thread.usage.needs_stored_total() {
                    let stored = match self
                        .storage
                        .as_ref()
                        .map(|storage| storage.last_session_cost(&thread.id))
                    {
                        Some(Ok(total)) => total,
                        Some(Err(error)) => {
                            eprintln!("会話の累計コストを読めない: {error:#}");
                            None
                        }
                        None => None,
                    };
                    thread.usage.resume_from(stored);
                }
                // 目標はエージェント側の会話の状態。新しい会話では消え、引き継いだ会話ならエージェントが
                // 送り直す（届くまでは前の表示を残す）。
                if !resumed {
                    thread.goal = None;
                }
            }
            // 上で先に畳んでいる（借用の外で処理する必要があるため）。
            AgentEvent::SessionLost | AgentEvent::Steered { .. } => {}
            // 起動してすぐ終わった: 終わり方と stderr の末尾をカードに出す（画面だけ・保存しない）。
            // transcript に残る失敗の 1 行は、続いて届く `Failed`（stderr を含まない文）が書く。
            AgentEvent::ExitedAtStartup(exited) => {
                thread.startup_exit = Some(exited);
            }
            // エージェント側の過去の会話の再生（O15）。開いた時点の transcript の**前**に積む
            // （load を待つ間に送った発話があっても順序を崩さない）。積むのは 1 つのスレッドにつき
            // 1 回だけ — 頼んでいないのに届いた物・2 回目は捨てる（同じ会話を二重に載せない）。
            // 再生の本文は acp_client が live のイベントとしては流さないので、ここ以外から入らない。
            AgentEvent::HistoryReplayed { items, omitted } => {
                if std::mem::take(&mut thread.replay_pending) {
                    let mut entries = history::entries_from_replay(items, omitted);
                    entries.append(&mut thread.entries);
                    thread.entries = entries;
                    thread.last_prompt = last_prompt_from_entries(&thread.entries);
                    if let Some(tail) = thread.entries.iter().rev().find_map(|entry| match entry {
                        Entry::Agent(text) => digest_tail(text),
                        _ => None,
                    }) {
                        thread.digest = Some(tail);
                    }
                    history_replayed = true;
                }
            }
            AgentEvent::TurnStarted => {
                // ACP が実際に prompt を送った＝ここから生成中。楽観 UI が取りこぼした場合
                // （deferred から走った 2 本目など）でもここで確実に running を立て直す。
                thread.running = true;
                thread.done = None;
                thread.session_note = None;
                if thread.turn_started_at.is_none() {
                    thread.turn_started_at = Some(std::time::Instant::now());
                }
            }
            AgentEvent::AgentChunk(text) => {
                stream_updated = true;
                // 連結するのは**まだ保存していない**末尾だけ。ターン終了で保存した本文に、待機中に
                // 届いた増分（エージェントが自分で続けたターン・背景タスクの報告）を足すと、その分は
                // DB に二度と書かれない。新しいエントリにすれば次の保存で残る。
                let tail_is_live = thread.entries.len() > thread.persisted_entries;
                match thread.entries.last_mut() {
                    Some(Entry::Agent(existing)) if tail_is_live => {
                        let mut combined = existing.to_string();
                        combined.push_str(&text);
                        *existing = combined.into();
                    }
                    _ => {
                        thread.entries.push(Entry::Agent(text.into()));
                        reveal_reset = animate_visible_stream; // 見えている新エントリだけ先頭から打つ
                    }
                }
                ensure_reveal = animate_visible_stream;
            }
            AgentEvent::ThoughtChunk(text) => {
                stream_updated = true;
                let tail_is_live = thread.entries.len() > thread.persisted_entries;
                match thread.entries.last_mut() {
                    Some(Entry::Thinking(existing)) if tail_is_live => {
                        let mut combined = existing.to_string();
                        combined.push_str(&text);
                        *existing = combined.into();
                    }
                    _ => {
                        thread.entries.push(Entry::Thinking(text.into()));
                        reveal_reset = animate_visible_stream;
                    }
                }
                ensure_reveal = animate_visible_stream;
            }
            AgentEvent::ToolStarted(mut info) => {
                Self::seat_note_tool_started(thread, &info);
                // サブエージェントの手順は親の下に畳む。親が transcript に居ない（先に届いた等）なら
                // 普通の手順として出す（行が消えて見えなくなるのを避ける）。
                if info
                    .parent
                    .as_deref()
                    .is_some_and(|parent| !has_step(&thread.entries, parent))
                {
                    info.parent = None;
                }
                thread.entries.push(build_step_entry(info));
            }
            AgentEvent::ToolUpdated(info) => {
                // 席の見張り（FLEET-V2 §5.8-4）: 許可を求めずに編集された＝決まりの漏れ。
                if let Some(tool) = Self::seat_check_tool_updated(thread, &info) {
                    seat_violation = Some((thread.name.clone(), tool));
                }
                // 更新で初めて親が分かった手順も親の下へ（親が transcript に居る時だけ）。
                let known_parent = info
                    .parent
                    .as_deref()
                    .filter(|parent| {
                        *parent != info.id.as_str() && has_step(&thread.entries, parent)
                    })
                    .map(SharedString::from);
                // 同 ID の直近 Step に、後追いの出力・差分・パスを反映する（Bash 出力や完了差分）。
                for entry in thread.entries.iter_mut().rev() {
                    if let Entry::Step {
                        id: Some(id),
                        tool,
                        args,
                        result,
                        result_lines,
                        diffs,
                        parent,
                    } = entry
                    {
                        if id.as_ref() == info.id.as_str() {
                            if parent.is_none() {
                                *parent = known_parent.clone();
                            }
                            if let Some(title) = &info.title {
                                if !title.is_empty() {
                                    if let Some(compact) = compact_shell_heredoc(title) {
                                        *tool = SharedString::from(compact.label());
                                        *args = SharedString::from(compact.into_content());
                                    } else {
                                        *tool = SharedString::from(title.clone());
                                    }
                                }
                            }
                            if args.is_empty() {
                                if let Some(path) = info.locations.first() {
                                    *args = SharedString::from(path.clone());
                                }
                            }
                            if !info.diffs.is_empty() {
                                *diffs = info.diffs.clone();
                            }
                            if let Some(output) = &info.output {
                                let (text, lines) = cap_output(output);
                                *result = Some(SharedString::from(text));
                                *result_lines = lines;
                            }
                            break;
                        }
                    }
                }
            }
            AgentEvent::Usage { used, size } => {
                thread.tokens_used = used.min(u32::MAX as u64) as u32;
                if size > 0 {
                    thread.tokens_max = size.min(u32::MAX as u64) as u32;
                }
                // アクティブ表示中のスレッドは生成中もカウントアップ補間で寄せる（UsageUpdate が
                // まばらでも数字が滑らかに増える）。非表示スレッド・非アクティブ窓は演出不要なので
                // 即時同期し idle 0% を保つ。
                if thread_index == active && panel_visibly_active {
                    start_token_ticker = true;
                } else {
                    thread.tokens_shown = thread.tokens_used as f32;
                }
            }
            // 会話の累計コスト（O11）。合算できるのは USD だけ（Claude は USD で送る）。
            AgentEvent::SessionCost { amount, currency } => {
                if currency.eq_ignore_ascii_case("USD") {
                    thread.usage.observe_total(amount);
                }
            }
            // レート制限（O11）はアカウント単位＝鍵が同じなら 1 つを共有する（末尾で反映）。鍵は
            // このセッションを立てた時の宛先と env（R08）。
            AgentEvent::RateLimits(limits) => {
                rate_limits = Some((thread.usage_key.clone(), limits));
            }
            // ターンに使ったトークン（O11）。TurnEnded でコストと一緒に台帳へ書く。
            AgentEvent::TurnUsage(tokens) => thread.usage.observe_tokens(tokens),
            AgentEvent::BackgroundWork(work) => {
                thread.background = work;
                if own_run_ended.is_some() {
                    let seen = thread_index == active && panel_visibly_active;
                    thread.mark_finished(TurnEnd::Completed, seen);
                    celebrate_now = thread_index == active;
                }
            }
            AgentEvent::Modes { modes, current } => {
                thread.available_modes = modes
                    .into_iter()
                    .map(|(id, name)| (SharedString::from(id), SharedString::from(name)))
                    .collect();
                stocked_modes = Some((thread.stock_key.clone(), thread.available_modes.clone()));
                let advertised_current = SharedString::from(current);
                // 権限の既定が「聞かずに進める」（O16）なら、希望の無いスレッドは広告の中の「聞かない」
                // モードで始める（無ければエージェントの既定のまま）。Chat は裁定を necoder が持つので対象外。
                if thread.permission_mode.is_empty()
                    && thread.chat.is_none()
                    && settings::bypass_permissions_by_default(cx)
                {
                    if let Some(bypass) = bypass_mode_among(&thread.available_modes) {
                        thread.permission_mode = bypass;
                    }
                }
                // スレッドが望む mode_id（sticky / 前タブ引き継ぎ）を正とし、広告に**その id が在るときだけ**
                // 合わせに行く。無ければ黙って広告 current を採る。照合は id の完全一致だけ＝
                // 表示名の綴り違いで外れる余地が無い（Zed の apply_default_config_options と同じ規律）。
                let desired = thread.permission_mode.clone();
                let offered = !desired.is_empty()
                    && thread.available_modes.iter().any(|(id, _)| *id == desired);
                if offered {
                    if desired != advertised_current {
                        if let Some(command_tx) = &thread.command_tx {
                            command_tx
                                .unbounded_send(SessionCommand::SetMode(desired.to_string()))
                                .ok();
                        }
                    }
                    thread.current_mode_id = desired;
                } else {
                    thread.permission_mode = advertised_current.clone();
                    thread.current_mode_id = advertised_current;
                }
            }
            AgentEvent::ModeChanged(id) => {
                // エージェント発の変更。id をそのまま持ち、表示名は描画時に引き直す。
                let id = SharedString::from(id);
                thread.permission_mode = id.clone();
                thread.current_mode_id = id;
            }
            AgentEvent::Configs(configs) => {
                // 新セッションは**自分の既定**を current として広告してくる。鵜呑みにすると sticky が
                // 毎回上書きされる＝「タブを開くたびにモデルが戻る」の正体。スレッド側の選択を正とし、
                // **広告に同じ value_id が在るときだけ** `set_config` で合わせに行く。
                //
                // 照合は value_id の完全一致だけ。表示名や系統名で当てにいかない（綴りの取り違えは
                // 静かに間違ったモデルを選ぶので、当たらない方が安全）。無ければ広告 current を採る。
                // 起動時は acp_client が `SessionPreferences` で希望を初回 prompt 前に適用済みなので、
                // 通常ここは一致して無送信（ここからの SetConfig はターン中 deferred＝初回ターンに
                // 間に合わない）。ターン途中の `ConfigOptionUpdate` と広告に無い値のフォールバックが担当。
                thread.configs = configs;
                stocked_configs = Some((thread.stock_key.clone(), thread.configs.clone()));
                for category in [ConfigCategory::Model, ConfigCategory::ThoughtLevel] {
                    let desired = match category {
                        ConfigCategory::Model => thread.model.clone(),
                        ConfigCategory::ThoughtLevel => thread.effort.clone(),
                        ConfigCategory::Mode | ConfigCategory::Other => continue,
                    };
                    // 借用を残さずに「desired は広告されているか / 広告 current は何か」を取り出す。
                    let Some((offered, advertised_current)) = thread
                        .configs
                        .iter()
                        .find(|config| config.category == category)
                        .map(|config| {
                            let offered = !desired.is_empty()
                                && config.offers(&ConfigValue::Id(desired.to_string()));
                            (offered, SharedString::from(config.current().to_stored()))
                        })
                    else {
                        continue;
                    };
                    if offered {
                        if advertised_current != desired {
                            send_set_config(thread, category, &desired);
                        }
                    } else {
                        // 未選択、またはこのエージェントが提供しない value_id → 広告 current を採用。
                        match category {
                            ConfigCategory::Model => thread.model = advertised_current,
                            ConfigCategory::ThoughtLevel => thread.effort = advertised_current,
                            ConfigCategory::Mode | ConfigCategory::Other => {}
                        }
                    }
                }
                adopt_advertised_options(thread);
            }
            AgentEvent::Plan(items) => {
                // プランは毎回全量で届く（ACP 仕様）ので**置換**。常設チェックリストが追従する。
                thread.plan = items;
            }
            AgentEvent::Commands(commands) => {
                // slash コマンドの一覧も毎回全量で届く＝置き換える（O2）。在庫にも控えて、
                // まだセッションの無い同じ agent のタブの `/` 補完に使う。
                thread.commands = commands;
                stocked_commands = Some((thread.agent.clone(), thread.commands.clone()));
            }
            AgentEvent::TitleChanged(title) => {
                // エージェントが会話名を付けた（Claude はターン終了の数秒後・Codex は /rename 等）。
                // この agent には以後、自前の命名（`claude -p` 等の子プロセス）を走らせない。
                titled_by_agent = Some(thread.agent.clone());
                // 人が付けた名前（改名モーダル・固定スレッド）は上書きしない。自動命名を切って
                // いる人の名前も動かさない（エージェントの命名も「自動命名」のうち）。
                // null（名前を消した）は何もしない＝今の名前を保つ。既定名へ戻すと付いていた
                // 名前が消え、自前の命名で付け直すのは余計な課金になるため。
                let auto_name = settings::get(cx).agent_auto_name;
                if let Some(title) = title.as_deref().and_then(agent_title_for_tab) {
                    if auto_name && !thread.name_is_custom && thread.name != title {
                        thread.name = title.clone();
                        agent_renamed = Some(title);
                    }
                }
            }
            AgentEvent::GoalChanged(goal) => thread.goal = goal,
            AgentEvent::GoalControls(actions) => thread.goal_actions = actions,
            AgentEvent::ElicitationRequest {
                message,
                fields,
                respond,
            } => {
                // 選択肢付き質問。回答するまで composer 上部にカードを出す（承認カードと同じ Blocked）。
                thread.digest = digest_tail(&message).or(thread.digest.take());
                thread.pending_elicitation = Some(PendingElicitation::new(
                    &thread.id,
                    message,
                    fields,
                    respond,
                    &self.theme,
                    thread.color,
                    cx,
                ));
            }
            AgentEvent::PermissionRequest {
                title,
                kind,
                paths,
                diffs,
                raw_input,
                mut options,
                tool_call_id,
                mcp_tool,
                respond,
            } => {
                // Codex の MCP は Execute として届く。シェルと区別し、未知の MCP は確認する。
                // 自前の読む道具だけは引数のパスを使って、添付かどうかを通常の裁定へ渡す。
                let (kind, paths) = if mcp_tool && thread.chat.is_some() {
                    let input = raw_input
                        .as_deref()
                        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok());
                    if let Some(input) = input.filter(|input| {
                        input["server"] == "necoder_chat"
                            && matches!(
                                input["tool"].as_str(),
                                Some("read_file" | "list_files" | "search")
                            )
                    }) {
                        let paths = input["arguments"]["path"]
                            .as_str()
                            .map(|path| vec![path.to_string()])
                            .unwrap_or(paths);
                        (Some(acp_client::ToolCallKind::Read), paths)
                    } else {
                        (Some(acp_client::ToolCallKind::Other), paths)
                    }
                } else {
                    (kind, paths)
                };
                // Chat は「ファイルを渡す = 触ってよいと伝える」で裁く（`chat.rs`）。それ以外は `None`。
                let connector_decision = Self::connector_permission(thread, &title, cx);
                let connector_decided = connector_decision.is_some();
                let chat_permission = connector_decision
                    .or_else(|| Self::chat_permission(thread, kind, &paths))
                    .or_else(|| {
                        Self::seat_permission(thread, kind, &title, &tool_call_id, mcp_tool)
                    });
                // checkpoint は**書かれる前**にここで切る（M12-2）。手動でも自動 Allow でも一本道。
                // 変更前内容は**常にディスクから全文を読む**。diff の old_text は Edit ツールだと
                // **置換ハンクの断片**であり、全文として保存すると restore がファイルを断片へ
                // 破壊する（2026-08-28 に agent_panel.rs 8700 行 → 5 行の実害）。読めない＝
                // checkpoint 時点で不在（新規作成）として None を残す（restore は削除で戻す）。
                // 読み書きは背景（Host は UI スレッド禁止）＋ 自動 Allow の応答はスナップショット
                // 完了**後**（エージェントが書く前に読む＝レース防止）。
                if !diffs.is_empty() {
                    // 色リンク（M12-4）は即記録。
                    let files: Vec<std::path::PathBuf> = diffs
                        .iter()
                        .map(|diff| std::path::PathBuf::from(&diff.path))
                        .collect();
                    for file in &files {
                        if !thread.touched_files.contains(file) {
                            thread.touched_files.push(file.clone());
                        }
                    }
                    files_touched = Some((files, thread.color));
                }
                // bypass permissions 選択中は UI 側でも自動 Allow する。エージェント側への
                // `set_mode` 反映にはレースがあり（初回ターン・ターン中切替は次ターンまで既定
                // モードのまま＝JOURNAL 2026-08-28）、その窓で届いた許可リクエストでユーザーを
                // 止めない。応答はスナップショット完了後＝checkpoint の一本道は env 自動と共通。
                let bypass_mode = is_bypass_mode(&thread.permission_mode);
                let mut auto_allow =
                    bypass_mode || std::env::var_os("NECODER_AUTO_ALLOW").is_some();
                let mut auto_choice = options
                    .iter()
                    .position(|option| {
                        matches!(
                            option.kind,
                            PermissionKind::Allow | PermissionKind::AllowAlways
                        )
                    })
                    .unwrap_or(0);
                let mut snapshot_paths: Vec<std::path::PathBuf> = diffs
                    .iter()
                    .map(|diff| std::path::PathBuf::from(&diff.path))
                    .collect();
                let mut chat_grantable = Vec::new();
                match chat_permission {
                    None => {}
                    // 許可は**今回だけ**で答える。「常に許可」を返すとエージェント側が自分の権限モードを
                    // 切り替えてしまい、以後のリクエストがここへ来なくなる（裁定は necoder が持ち続ける）。
                    Some(chat::ChatPermission::Allow) => {
                        auto_allow = true;
                        auto_choice = options
                            .iter()
                            .position(|option| option.kind == PermissionKind::Allow)
                            .unwrap_or(auto_choice);
                    }
                    Some(chat::ChatPermission::Deny { notice }) => {
                        auto_allow = true;
                        auto_choice = options
                            .iter()
                            .position(|option| option.kind == PermissionKind::Reject)
                            .or_else(|| {
                                options
                                    .iter()
                                    .position(|option| option.kind == PermissionKind::RejectAlways)
                            })
                            .unwrap_or(options.len().saturating_sub(1));
                        snapshot_paths.clear(); // 書かせないので控えも要らない
                        thread
                            .entries
                            .push(Entry::Agent(SharedString::from(notice)));
                        permission_waiting = false;
                    }
                    Some(chat::ChatPermission::Ask { grantable }) => {
                        auto_allow = false;
                        // 「常に許可」は Chat では「このチャットでは以後許可」の意味（添付への書き込みを
                        // necoder 側で覚える）。覚える対象が無いリクエストでは出さない。
                        // **選択肢は消さない** — 応答はエージェントが送ってきた並びの添字なので、
                        // 間引くと別の選択肢を選んだことになる。出さない判断は描画側でする。
                        for option in &mut options {
                            if option.kind == PermissionKind::AllowAlways {
                                option.label =
                                    if settings_core::parse_connector_tool(&title).is_some() {
                                        i18n::t!("chat.connector_always_allow")
                                    } else {
                                        i18n::t!("chat.allow_in_this_chat")
                                    };
                            }
                        }
                        chat_grantable = grantable;
                    }
                }
                if auto_allow && (thread.chat.is_some() || connector_decided) {
                    permission_waiting = false; // 聞いていないので「承認待ち」を鳴らさない
                }
                let storage = self.storage.clone();
                let host = self.dest_host.clone();
                let thread_id = thread.id.clone();
                let label =
                    i18n::t!("agent.permission_files", "title" => title, "n" => diffs.len());
                if !auto_allow {
                    // 遷移スナップショット（P1 素材①）: Blocked = 何の許可を待っているか。
                    thread.digest = Some(flatten_digest_line(&title));
                    thread.pending_permission = Some(PendingPermission {
                        remote_id: new_thread_id(),
                        title: SharedString::from(title),
                        diffs,
                        raw_input: raw_input.map(SharedString::from),
                        options,
                        respond: respond.clone(),
                        since: std::time::Instant::now(),
                        chat_grantable,
                    });
                }
                if !snapshot_paths.is_empty() && storage.is_some() {
                    let entry_label = label.clone();
                    let thread_id_for_entry = thread_id.clone();
                    cx.spawn(async move |panel, cx| {
                        let checkpoint_id =
                            cx.background_executor()
                                .spawn(async move {
                                    let blobs = storage::default_blobs_dir()?;
                                    let storage = storage?;
                                    let snapshot: Vec<(std::path::PathBuf, Option<String>)> =
                                        snapshot_paths
                                            .into_iter()
                                            .map(|path| {
                                                // 書かれる前の今、ディスクの全文を読む（old_text は断片の
                                                // ことがあるので使わない）。
                                                let content = host.read_file(&path).ok().and_then(
                                                    |content| String::from_utf8(content.bytes).ok(),
                                                );
                                                (path, content)
                                            })
                                            .collect();
                                    storage
                                        .save_checkpoint(&thread_id, &label, snapshot, &blobs)
                                        .ok()
                                })
                                .await;
                        // スナップショットが済んでから許可を返す（自動許可の場合）。
                        if auto_allow {
                            respond.unbounded_send(auto_choice).ok();
                        }
                        if let Some(id) = checkpoint_id {
                            let _ = panel.update(cx, |panel, cx| {
                                if let Some(thread) = panel
                                    .threads
                                    .iter_mut()
                                    .find(|thread| thread.id == thread_id_for_entry)
                                {
                                    thread.entries.push(Entry::Checkpoint {
                                        id,
                                        label: SharedString::from(entry_label),
                                    });
                                    cx.notify();
                                }
                            });
                        }
                    })
                    .detach();
                } else if auto_allow {
                    respond.unbounded_send(auto_choice).ok();
                }
                // 承認待ちの間もターンは継続中（running のまま＝祈るマスコットで「待ち」を示す）。
            }
            AgentEvent::TurnEnded { reason } => {
                // この turn で積まれた entries を DB へ（M12-1）。
                // （thread 借用中なので index 経由で後段に回す）
                thread.running = false;
                thread.pending_permission = None; // 念のため（通常は応答時に消える）
                let seen = thread_index == active && panel_visibly_active;
                thread.mark_finished(reason, seen);
                // アクティブスレッドの**正常完了**でマスコットがバンザイ（数秒だけ）。中断/失敗では祝わない。
                celebrate_now = thread_index == active && reason == TurnEnd::Completed;
            }
            // 失敗ではない知らせ（MCP サーバを渡せなかった等）。1 行出すだけで、走行状態は触らない。
            AgentEvent::Notice(message) => {
                thread
                    .entries
                    .push(Entry::Agent(SharedString::from(message)));
            }
            // claude.ai のコネクタを取り損ねたプロセスを起こし直している / 起こし直しても繋がらなかった
            // （Chat・acp_client が送り直しまで面倒を見る）。走行状態は触らない（ターンは続いている）。
            // 状態そのものは acp_client が判断に使う（UI は上の 2 つの知らせだけを出す）。
            AgentEvent::Connectors(_) => {}
            AgentEvent::ConnectorsReconnecting => {
                thread.entries.push(Entry::Agent(SharedString::from(i18n::t!(
                    "agent.connectors_reconnecting"
                ))));
            }
            AgentEvent::ConnectorsUnavailable => {
                thread.entries.push(Entry::Agent(SharedString::from(i18n::t!(
                    "agent.connectors_unavailable"
                ))));
            }
            // 接続を渡すので task.env から読まなかった変数（issue #38 H3）。走行状態は触らない。
            AgentEvent::TaskEnvSkipped(names) => {
                thread
                    .entries
                    .push(Entry::Agent(SharedString::from(i18n::t!(
                        "agent.connection_task_env_skipped",
                        "names" => names.join(", ")
                    ))));
            }
            // 未ログイン。方式を選ばせる（失敗の行は出さない・セッションは待っている）。
            AgentEvent::AuthRequired { choices, detail } => {
                thread.auth_required = true;
                thread.auth_choices = choices;
                // 走っていた＝送った発話が断られた。先張りの断りは知らせも再送もしない。
                let refused_prompt = std::mem::take(&mut thread.running);
                thread.drop_held_prompt();
                thread.auth_resend |= refused_prompt;
                thread.pending_permission = None;
                thread.pending_elicitation = None;
                // `None` = 捨てた prompt の知らせ（進行中のログインはそのまま）。理由つき = 通らなかった。
                if detail.is_some() {
                    thread.auth_detail = detail;
                    thread.auth_login = None;
                }
                if refused_prompt && (thread_index != active || !panel_visibly_active) {
                    thread.done = Some(TurnEnd::Interrupted);
                    thread.done_at = Some(std::time::Instant::now());
                }
            }
            AgentEvent::AuthLoginUrl(url) => {
                if let Some(login) = thread.auth_login.as_mut() {
                    login.url = Some(url);
                }
            }
            AgentEvent::AuthLoginCompleted => {
                thread.auth_required = false;
                thread.auth_choices.clear();
                thread.auth_login = None;
                thread.auth_detail = None;
                logged_in = std::mem::take(&mut thread.auth_resend);
            }
            AgentEvent::Failed(error) => {
                // 遷移スナップショット（P1 素材③）: Failed = エラー文字列（1 行に畳む）。
                thread.digest = digest_tail(&error).or(thread.digest.take());
                thread
                    .entries
                    .push(Entry::Agent(SharedString::from(i18n::t!(
                        "agent.error_prefix",
                        "message" => &error
                    ))));
                thread.running = false;
                thread.drop_held_prompt();
                // 認証切れ（OAuth 失効等）は一般の失敗と分け、composer 上部に「再ログインが必要」
                // カードを立てる。**セッションは捨てない**: claude-agent-acp はこのセッションを
                // sign-out respawn 対象として記憶し、ユーザーが再ログインした後の次の prompt で
                // Claude セッションを resume 付きで作り直す（文脈が続く）。プロセスを殺すと
                // その経路を自分で潰すことになる（adapter 0.75.1 の `respawnSignedOutSession`）。
                if acp_client::is_auth_failure(&error) {
                    thread.auth_required = true;
                    thread.auth_resend = true;
                    thread.pending_permission = None;
                    thread.pending_elicitation = None;
                }
                // セッション終了（query ストリーム死亡・プロセス異常終了・resume 失敗）は同じ
                // 送信路へ何を送っても拒まれるので、ここで捨てて次の送信で新プロセスを立てる。
                if acp_client::is_session_ended(&error) {
                    thread.command_tx = None;
                }
                // 失敗も「注意を要する終わり方」＝裏のスレッドは Done(中断) として灯す。
                if thread_index != active || !panel_visibly_active {
                    thread.done = Some(TurnEnd::Interrupted);
                    thread.done_at = Some(std::time::Instant::now());
                }
            }
        }
        self.persist_unseen_changes();
        // 引き継げた会話も書く: エージェント側の過去の会話を開いた時（O15）は、load が成功して初めて
        // この id が necoder の会話になる（失敗したら新しい id だけが残り、元の会話は一覧に残る）。
        if session_id_changed || resumed_session {
            self.persist_session_id(thread_index);
        }
        if history_replayed {
            // 再生した会話は necoder のスレッドの本文として残す（再起動後も DB から読める・全文検索に
            // 載る）。ターンの途中なら、途切れた本文を残さないよう終わった時の保存に任せる。
            if self
                .threads
                .get(thread_index)
                .is_some_and(|thread| !thread.running)
            {
                self.persist_thread(thread_index);
            }
            if thread_index == active {
                self.reset_transcript_list(true);
                self.refresh_transcript_search(cx);
            }
        }
        if let Some((files, color)) = files_touched {
            cx.emit(PanelEvent::FilesTouched { files, color });
        }
        if let Some((thread, tool)) = seat_violation {
            // ターンを止めてから知らせる（止めないと同じ漏れが続く）。
            self.cancel_turn(thread_index, cx);
            cx.emit(PanelEvent::SeatViolation {
                thread,
                tool: SharedString::from(tool),
            });
        }
        let finished = turn_finished || own_run_ended.is_some();
        if finished {
            // 完了音（設定 on・成功時のみ）。
            if turn_succeeded || own_run_ended.is_some() {
                self.ring_done(thread_index, cx);
            }
            self.sync_running_registry(cx); // 実行中 → 完了をダッシュボードへ（M12-12）
            self.persist_thread(thread_index); // turn 確定分を DB へ（M12-1）
            if turn_finished {
                self.record_turn_usage(thread_index, cx); // トークンとコストを台帳へ（O11）
                self.maybe_auto_name(thread_index, cx); // 初回ターン後、既定名なら AI がタイトルを付ける（#6）
            }
            self.maybe_tier2_summary(thread_index, cx); // ✳ 1 行要約（P4・Done/Failed 遷移のみ）
            if let Some(thread) = self.threads.get(thread_index) {
                let elapsed = own_run_ended
                    .or_else(|| thread.turn_started_at.map(|at| at.elapsed()))
                    .map(|elapsed| human_elapsed(elapsed.as_secs()))
                    .unwrap_or_default();
                // 窓の中のトーストの文。終わり方で言い分ける（起動に失敗したのに「完了」と出していた。
                // OS 通知の方は元から `AgentAlert::from_outcome` で分けている）。
                let summary = match turn_outcome {
                    TurnOutcome::Failed => {
                        SharedString::from(i18n::t!("agent.turn_failed", "elapsed" => elapsed))
                    }
                    TurnOutcome::Interrupted => {
                        SharedString::from(i18n::t!("agent.turn_interrupted", "elapsed" => elapsed))
                    }
                    TurnOutcome::Completed if thread.touched_files.is_empty() => {
                        SharedString::from(i18n::t!("agent.done", "elapsed" => elapsed))
                    }
                    TurnOutcome::Completed => SharedString::from(
                        i18n::t!("agent.done_touched", "elapsed" => elapsed, "n" => thread.touched_files.len()),
                    ),
                };
                cx.emit(PanelEvent::TurnEnded {
                    thread: thread.name.clone(),
                    thread_id: SharedString::from(thread.id.clone()),
                    color: thread.color,
                    summary,
                    digest: thread.digest.clone(),
                    outcome: turn_outcome,
                    muted: thread.muted,
                    unprompted: own_run_ended.is_some(),
                });
            }
        }
        if finished {
            self.preview_exists.borrow_mut().clear();
            self.refresh_chat_rows(cx);
            self.refresh_transcript_search(cx); // 会話が伸びた＝一致も数え直す
            if let Some(thread) = self.threads.get_mut(thread_index) {
                thread.last_active_at_ms = now_unix_ms();
            }
            self.schedule_idle_agent_sweep(cx);
        }
        // 先張りのまま 1 度も送らないセッションにはターン終了が来ない。立った時点でも見回りを予約する。
        if session_started {
            self.schedule_idle_agent_sweep(cx);
        }
        // ターンの外で働いた分も「使った」に数える（ターン終了は来ない）。
        if worked_outside_turn {
            if let Some(thread) = self.threads.get_mut(thread_index) {
                thread.last_active_at_ms = now_unix_ms();
            }
            // 裏の作業が変われば、待つ時間は伸びも縮みもする。本文の増分は数が多いので、予約がある
            // うちは仕掛け直さない（来た時にまだ早ければ、見回りが自分で次を決める）。
            if background_changed || self.idle_sweep.is_none() {
                self.schedule_idle_agent_sweep(cx);
            }
            // 画面の状態は「待機中」のまま変わらなくても、コンピュータを寝かせない訳（`awake_need`）は変わる。
            if background_changed {
                self.sync_running_registry(cx);
            }
        }
        // 自分から動いて書いた本文は、出そろったところで DB へ書く。次のターンの終わりを待つと、その前に
        // necoder を終えた時に会話から消える。
        if quiet_outside_turn
            && self
                .threads
                .get(thread_index)
                .is_some_and(Thread::has_unsaved_entries)
        {
            self.persist_thread(thread_index);
        }
        if permission_waiting || elicitation_waiting {
            if let Some(thread) = self.threads.get_mut(thread_index) {
                thread.own_runs.asked_a_person();
            }
        }
        if permission_waiting {
            self.sync_running_registry(cx); // Blocked をレール/フッター/⌘O のロールアップへ即時反映
            self.ring_waiting(thread_index, cx);
            if let Some(thread) = self.threads.get(thread_index) {
                cx.emit(PanelEvent::PermissionWaiting {
                    thread: thread.name.clone(),
                    thread_id: SharedString::from(thread.id.clone()),
                    thread_index,
                    color: thread.color,
                    title: thread
                        .pending_permission
                        .as_ref()
                        .map(|pending| pending.title.clone())
                        .unwrap_or_default(),
                    muted: thread.muted,
                });
            }
        }
        if elicitation_waiting {
            self.sync_running_registry(cx); // Blocked（回答待ち）をレール/フッター/⌘O へ即時反映
            self.ring_waiting(thread_index, cx);
            // 承認待ちと同じ網に載せる（トースト・statusbar の待ち表示・要対応・バッジ・OS 通知・O12）。
            if let Some(thread) = self.threads.get(thread_index) {
                cx.emit(PanelEvent::QuestionWaiting {
                    thread: thread.name.clone(),
                    thread_id: SharedString::from(thread.id.clone()),
                    thread_index,
                    color: thread.color,
                    message: thread
                        .pending_elicitation
                        .as_ref()
                        .map(|pending| pending.message.clone())
                        .unwrap_or_default(),
                    muted: thread.muted,
                });
            }
        }
        if start_token_ticker {
            self.ensure_token_ticker(cx);
        }
        if celebrate_now {
            self.start_celebrate(cx);
        }
        if stream_updated && thread_index == active {
            // 末尾追従は `FollowMode::Tail` が prepaint で行う（底に居る時だけ張り付き、遡ると止まる）。
            self.sync_live_reveal(reveal_reset, ensure_reveal, cx);
        }
        // ターン開始（ACP 実送信）をレール/フッター/⌘O のロールアップへ即時反映（生成中を灯す）。
        if turn_started {
            self.sync_running_registry(cx);
        }
        if held_prompt_lost {
            if let Some(thread) = self.threads.get_mut(thread_index) {
                thread.command_tx = None;
            }
            self.fail_turn(thread_index, &i18n::t!("agent.err_session_lost"), cx);
        }
        // ターン完了で、そのスレッドに送信待ちがあれば次を自動フラッシュ（キュー→新ターン）。
        // 送信はスレッド宛て（表示中のタブを変えない）なので、裏のタブでも完了した時点で流す。
        if turn_finished {
            self.flush_queued_prompt_at(thread_index, cx);
        }
        // ログインが通った: 断られていた最後の発話を同じセッションへ送り直す。
        if logged_in {
            self.resend_last_prompt_at(thread_index, cx);
        }
        if let Some((key, configs)) = stocked_configs {
            let key = key.unwrap_or_else(|| self.prospective_stock_key_at(thread_index, cx));
            self.catalog.entry(key).or_default().configs = configs;
        }
        if let Some((key, modes)) = stocked_modes {
            let key = key.unwrap_or_else(|| self.prospective_stock_key_at(thread_index, cx));
            self.catalog.entry(key).or_default().modes = modes;
        }
        if let Some((agent, commands)) = stocked_commands {
            self.harness_stock.entry(agent).or_default().commands = commands;
        }
        if let Some((key, limits)) = rate_limits {
            // 鍵は「エージェント + 動かしている場所 + 認証の環境」（R08・SSH 先や別の環境の値と混ぜない）。
            // セッションを立てた時の鍵を使う（今の設定から作り直すと、切り替える前から動いている
            // セッションの値が新しい鍵に入ってしまう）。
            let key = key.unwrap_or_else(|| self.prospective_usage_key(thread_index, cx));
            // `default_global` は観測者（全ウィンドウの statusbar）を起こす＝値が変わった時だけ呼ぶ。
            cx.default_global::<usage::UsageLimits>()
                .record(key, limits, now_unix_ms());
        }
        if let Some(agent) = titled_by_agent {
            self.harness_stock.entry(agent).or_default().sends_titles = true;
        }
        if let Some(name) = agent_renamed {
            // 自動命名と同じ出口（Task 名の引き継ぎ・一覧の更新）。保存はメタだけ — ターンの途中に
            // 届くこともあり（Codex は最初のターンの終わり際に仮の名前を送る）、本文まで書くと
            // 生成中の途切れた本文が DB に残る。
            cx.emit(PanelEvent::ThreadAutoNamed { name });
            self.persist_thread_meta(thread_index);
            self.refresh_chat_rows(cx);
            self.sync_running_registry(cx);
        }
        cx.notify();
    }

    /// 実行中の末尾が Agent/Thinking なら (表示文字数, ストリーム同一鍵) を返す。鍵は
    /// thread.id + entry index + kind で、変わったら別ストリーム＝タイプライタを仕切り直す。
    fn live_stream_target(&self) -> Option<(usize, SharedString)> {
        let thread = self.threads.get(self.active)?;
        if !thread.running {
            return None;
        }
        let (text, kind_tag) = match thread.entries.last()? {
            Entry::Agent(text) => (text, "agent"),
            Entry::Thinking(text) => (text, "thinking"),
            _ => return None,
        };
        let key = SharedString::from(format!(
            "{}:{}:{kind_tag}",
            thread.id,
            thread.entries.len() - 1
        ));
        Some((text.chars().count(), key))
    }

    /// タイプライタの reveal（今どこまで打ったか）を現在の末尾本文へ同期する。別ビューを廃し
    /// 生成中も `push_selectable` の選択可能パスで描くため、パネル側は表示末尾だけを持つ
    /// （旧 sync_streaming_text の後継・2026-08-26 一本化）。`animate=false` は即全開示。
    fn sync_live_reveal(&mut self, reset: bool, animate: bool, cx: &mut Context<Self>) {
        let Some((target, key)) = self.live_stream_target() else {
            self.live_key = None;
            return;
        };
        let new_stream = self.live_key.as_ref() != Some(&key);
        self.live_key = Some(key);
        if !animate {
            self.live_reveal = target;
        } else if reset {
            self.live_reveal = 0;
        } else if new_stream {
            // 既に長い本文へタブを切り替えた時は打ち直さず、短い新エントリだけ先頭から打つ。
            self.live_reveal = if target <= 256 { 0 } else { target };
        } else {
            self.live_reveal = self.live_reveal.min(target);
        }
        if animate {
            self.ensure_live_ticker(cx);
        }
    }

    /// タイプライタの 40ms 時計。reveal を末尾へ寄せ、パネルへ notify する。旧 StreamingTextView の
    /// 別クロックと違い通知先はパネル本体なので、生成中の本文も過去本文と同じ選択機構に載る。
    /// 多重起動しない・追いついたら止まる・パネルが非表示になったら即全開示して止まる。
    fn ensure_live_ticker(&mut self, cx: &mut Context<Self>) {
        if self.live_ticker {
            return;
        }
        let Some((target, _)) = self.live_stream_target() else {
            return;
        };
        if self.live_reveal >= target {
            return;
        }
        self.live_ticker = true;
        cx.spawn(async move |panel, cx| {
            loop {
                let done = panel
                    .update(cx, |panel, cx| {
                        let Some((target, _)) = panel.live_stream_target() else {
                            return true;
                        };
                        // パネルが最近描画されていない（タブ切替/非表示）なら演出を打ち切り即全開示。
                        let visible = panel.window_active
                            && panel.live_rendered_at.is_some_and(|at| {
                                at.elapsed() < std::time::Duration::from_millis(750)
                            });
                        if !visible {
                            panel.live_reveal = target;
                            return true;
                        }
                        if panel.live_reveal < target {
                            let remaining = target - panel.live_reveal;
                            // 初速を上げ末尾でも 16 文字/40ms（＝400 字/秒）＝ ACP の到着に UI が遅れない。
                            let step = (remaining / 3).max(16);
                            panel.live_reveal = panel.live_reveal.saturating_add(step).min(target);
                            cx.notify();
                        }
                        panel.live_reveal >= target
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(40))
                    .await;
            }
            panel
                .update(cx, |panel, cx| {
                    panel.live_ticker = false;
                    // 停止と最後のチャンク到着が競っていたら打ち直しをかける。
                    if let Some((target, _)) = panel.live_stream_target() {
                        if panel.live_reveal < target {
                            cx.notify();
                        }
                    }
                })
                .ok();
        })
        .detach();
    }

    fn ensure_second_ticker(&mut self, cx: &mut Context<Self>) {
        if self.second_ticker || !self.active_thread_running() || !self.window_active {
            return;
        }
        self.second_ticker = true;
        cx.spawn(async move |panel, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(1))
                .await;
            let keep_running = panel
                .update(cx, |panel, cx| {
                    let keep_running = panel.is_visibly_active() && panel.active_thread_running();
                    if keep_running {
                        cx.notify();
                    } else {
                        panel.second_ticker = false;
                    }
                    keep_running
                })
                .unwrap_or(false);
            if !keep_running {
                break;
            }
        })
        .detach();
    }

    /// 成功直後にマスコットをバンザイさせる。約2.4秒で Idle に戻す（世代番号で古いタイマーを無効化）。
    /// バンザイ中も共有の離散時計だけで再生し、独立した描画ループは増やさない。
    fn start_celebrate(&mut self, cx: &mut Context<Self>) {
        self.celebrating = true;
        self.celebrate_gen = self.celebrate_gen.wrapping_add(1);
        let generation = self.celebrate_gen;
        cx.spawn(async move |panel, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(2400))
                .await;
            panel
                .update(cx, |panel, cx| {
                    if panel.celebrate_gen == generation {
                        panel.celebrating = false;
                        cx.notify();
                    }
                })
                .ok();
        })
        .detach();
    }

    /// トークン表示のカウントアップ補間を回す（多重起動しない）。アクティブ表示中は生成中も含め、
    /// `tokens_shown` を `tokens_used` へ 20fps で寄せる（UsageUpdate がまばらでも滑らかに増える）。
    /// 追いついたら停止し、次の UsageUpdate で再起動する（非表示・非アクティブ時は即時同期）。
    fn ensure_token_ticker(&mut self, cx: &mut Context<Self>) {
        if self.token_ticker {
            return;
        }
        self.token_ticker = true;
        cx.spawn(async move |panel, cx| {
            loop {
                let done = panel
                    .update(cx, |panel, cx| {
                        if !panel.is_visibly_active() || cx.reduce_motion() {
                            if let Some(thread) = panel.threads.get_mut(panel.active) {
                                thread.tokens_shown = thread.tokens_used as f32;
                            }
                            return true;
                        }
                        let Some(thread) = panel.threads.get_mut(panel.active) else {
                            return true;
                        };
                        let target = thread.tokens_used as f32;
                        let diff = target - thread.tokens_shown;
                        if diff.abs() < 0.75 {
                            thread.tokens_shown = target;
                            cx.notify();
                            return true;
                        }
                        // 指数イージング（速く始まりゆっくり収束）＋最低歩幅で確実に到達。
                        let step = diff * 0.22;
                        let step = if step.abs() < 1.0 {
                            diff.signum()
                        } else {
                            step
                        };
                        thread.tokens_shown += step;
                        cx.notify();
                        false
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(50))
                    .await;
            }
            panel
                .update(cx, |panel, _cx| {
                    panel.token_ticker = false;
                })
                .ok();
        })
        .detach();
    }

    /// Tier 2 遷移スナップショット（✳ 1 行要約・P4）: Done/Failed 遷移の直後に oneshot で生成する。
    /// スレッド命名（`maybe_auto_name`）と同じ機構＝**既定 Agent の CLI**・対応外エージェントや失敗は
    /// 静かに Tier 1 のまま（UI が欠けない）。**要約は状態を上書きしない**（文を添えるだけ）。
    fn maybe_tier2_summary(&mut self, thread_index: usize, cx: &mut Context<Self>) {
        if !settings::get(cx).tier2_summaries {
            return;
        }
        let Some(thread) = self.threads.get(thread_index) else {
            return;
        };
        // 素材 = 最後の指示 + 最終応答の末尾（Failed はエラー行が最後の Agent entry に積まれている）。
        let last_user = thread.entries.iter().rev().find_map(|entry| match entry {
            Entry::User(text) => Some(text.chars().take(300).collect::<String>()),
            _ => None,
        });
        let Some(last_agent) = thread.entries.iter().rev().find_map(|entry| match entry {
            Entry::Agent(text) => {
                let tail: String = text
                    .chars()
                    .rev()
                    .take(1200)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                Some(tail)
            }
            _ => None,
        }) else {
            return; // 本文の無いターン（ツールのみ等）は Tier 1 のまま
        };
        let result_line = i18n::t!("agent.summary_input_result", "result" => &last_agent);
        let input = match last_user {
            Some(user) => format!(
                "{}\n\n{result_line}",
                i18n::t!("agent.summary_input", "instruction" => user)
            ),
            None => result_line,
        };
        let Some(cwd) = self.session_cwd(thread_index) else {
            return;
        };
        let host = self.dest_host.clone();
        let Some(template) = default_oneshot_template(cx) else {
            return; // oneshot テンプレ無し → Tier 1 のみに自然フォールバック
        };
        let thread_id = thread.id.clone();
        cx.spawn(async move |panel, cx| {
            // 引用符 / $ / バッククォート禁止（sh -c 埋め込み・oneshot_line_on の約束）。
            let prompt = i18n::t!("agent.summary_prompt");
            let generated = cx
                .background_executor()
                .spawn(async move {
                    project::oneshot_line_on(host.as_ref(), &cwd, &input, template, &prompt, 60)
                })
                .await;
            let Ok(line) = generated else {
                return; // CLI 未導入・失敗 → Tier 1 表示のまま（静かに諦める）
            };
            let _ = panel.update(cx, |panel, cx| {
                if let Some(index) = panel.thread_index_by_id(&thread_id) {
                    let thread = &mut panel.threads[index];
                    if thread.running {
                        return; // 生成待ちの間に次ターンが始まった＝古い要約は捨てる
                    }
                    let line = SharedString::from(line);
                    thread.tier2 = Some(line.clone());
                    let name = thread.name.clone();
                    cx.emit(PanelEvent::SummaryReady {
                        thread: name,
                        tier2: line,
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 承認待ちの権限リクエストに、選んだ選択肢の**添字**で応答する（許可/拒否ボタンのクリック）。
    /// respond へ送ると acp_client 側がブロックを解いてエージェントに `Selected(option_id)` を返す。
    /// checkpoint / 色リンクは PermissionRequest 受信時に記録済み（M12-2 の一本道）。
    fn answer_permission(&mut self, option_index: usize, cx: &mut Context<Self>) {
        self.respond_permission(self.active, option_index, cx); // 管制のインライン操作と同じ一本道（P3）
    }

    /// checkpoint へ巻き戻す（blob の変更前内容をディスクへ書き戻し・M12-2）。
    /// 書き込みは背景（Host は UI スレッド禁止）。watch が開いているバッファを自動リロードする。
    fn restore_checkpoint(&mut self, checkpoint_id: i64, cx: &mut Context<Self>) {
        let Some(storage) = self.storage.clone() else {
            return;
        };
        let Some(blobs) = storage::default_blobs_dir() else {
            return;
        };
        let host = self.dest_host.clone();
        cx.spawn(async move |panel, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let files = storage.load_checkpoint(checkpoint_id, &blobs)?;
                    let mut restored = 0usize;
                    for (path, content) in files {
                        match content {
                            Some(content) => {
                                host.write_file(
                                    &path,
                                    content.as_bytes(),
                                    host::WriteCondition::Any,
                                )?;
                                restored += 1;
                            }
                            None => {
                                // checkpoint 時点で存在しなかった = 巻き戻しでは消す（local のみ）。
                                let _ = std::fs::remove_file(&path);
                                restored += 1;
                            }
                        }
                    }
                    Ok::<usize, anyhow::Error>(restored)
                })
                .await;
            let _ = panel.update(cx, |_panel, cx| {
                match result {
                    Ok(count) => eprintln!("checkpoint 復元: {count} ファイルを書き戻した"),
                    Err(error) => eprintln!("checkpoint 復元に失敗: {error:#}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// ターンを失敗として畳む（エラー行を積み running を下ろす）。
    fn fail_turn(&mut self, thread_index: usize, message: &str, cx: &mut Context<Self>) {
        let failed = if let Some(thread) = self.threads.get_mut(thread_index) {
            thread.digest = digest_tail(message).or(thread.digest.take()); // P1 素材③
            thread
                .entries
                .push(Entry::Agent(SharedString::from(i18n::t!(
                    "agent.error_prefix",
                    "message" => message
                ))));
            thread.running = false;
            thread.drop_held_prompt();
            Some((
                thread.name.clone(),
                SharedString::from(thread.id.clone()),
                thread.color,
                thread.muted,
            ))
        } else {
            None
        };
        if let Some((thread, thread_id, color, muted)) = failed {
            cx.emit(PanelEvent::TurnFailed {
                thread,
                thread_id,
                color,
                message: SharedString::from(message.to_string()),
                muted,
            });
        }
        cx.notify();
    }

    // ── 描画 ──

    fn render_thread_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.clone();
        let active = self.active;
        div()
            .flex()
            .items_stretch()
            .w_full()
            .h(px(THREAD_TABS_HEIGHT))
            .flex_none()
            .border_b_1()
            .border_color(theme.border)
            // Σ 台帳チップ（M12-13）: 全スレッドのトークン累計（live）。DB 側累計は threads.tokens_used。
            .child({
                let total: u64 = self
                    .threads
                    .iter()
                    .map(|thread| thread.tokens_used as u64)
                    .sum();
                div()
                    .id("token-ledger")
                    .flex()
                    .items_center()
                    .px(px(8.))
                    .flex_none()
                    .text_size(px(10.5))
                    .text_color(theme.fg2)
                    .child(SharedString::from(format!(
                        "Σ {:.1}k",
                        total as f32 / 1000.0
                    )))
            })
            // タブ列だけを横スクロール領域にする（Σ と ＋ は両端で固定）。overflow_x_scroll 単体で
            // 縦ホイールも横送りにマップされる（GPUI div.rs: y 非スクロール時に delta.y→delta.x）。
            .child(
                div()
                    .id("thread-tabs-scroll")
                    .flex()
                    .items_stretch()
                    .flex_1()
                    .h_full()
                    .overflow_x_scroll()
                    .track_scroll(&self.tabs_scroll)
                    .children(self.threads.iter().enumerate().map(|(index, thread)| {
                        let is_active = index == active;
                        let color = thread.color;
                        let drop_highlight = theme.bg2;
                        let tab_name = thread.name.clone();
                        let activity = thread.activity();
                        let state_layers = thread_state_layers(
                            format!("thread-tab-state-{index}"),
                            &theme,
                            color,
                            activity,
                            thread
                                .done_at
                                .is_some_and(|at| at.elapsed() < attention::FINISH_FLASH),
                            StateEdge::Top,
                            self.window_active && !cx.reduce_motion(),
                        );
                        div()
                            .id(("thread-tab", index))
                            .relative()
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .flex_none() // スクロール領域では潰さず自然幅を保つ（数が増えたら溢れさせてスクロール）
                            .h_full()
                            .border_r_1()
                            .border_color(theme.border)
                            .cursor_pointer()
                            // Zed 流の即時 hover（bg1）。アクティブは常時 bg1。id で hover 再描画を保証。
                            .hover(|style| style.bg(theme.bg1))
                            .when(is_active, |element| element.bg(theme.bg1))
                            // アクティブスレッドタブ上線 = スレッド色（UI-SPEC §6）
                            .child(div().h(px(2.)).w_full().bg(if is_active {
                                color
                            } else {
                                theme.bg0
                            }))
                            .children(state_layers)
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.))
                                    .px(px(12.))
                                    .text_size(px(12.))
                                    .text_color(if is_active || wants_attention(activity) {
                                        theme.fg0
                                    } else if activity == ThreadActivity::Idle {
                                        theme.fg2
                                    } else {
                                        theme.fg1
                                    })
                                    .when(wants_attention(activity), |element| {
                                        element.font_weight(FontWeight::BOLD)
                                    })
                                    .child(activity_dot(
                                        ("thtab-dot", index),
                                        8.0,
                                        color,
                                        thread.activity(),
                                    ))
                                    // どのエージェントで話しているか（Claude/Codex…）をアイコンで（設定画面と同じ在庫）。
                                    .child(agent_badge(&thread.agent, 14.0))
                                    .child(thread.name.clone())
                                    // × 閉じる（最後の1枚も閉じられる＝空状態へ）。クリックはタブ切替へ伝播させない。
                                    .child(
                                        div()
                                            .id(("thtab-close", index))
                                            .flex_none()
                                            .px(px(3.))
                                            .rounded(px(4.))
                                            .text_color(theme.fg2)
                                            .cursor_pointer()
                                            .hover(|style| {
                                                style.text_color(theme.fg0).bg(theme.bg2)
                                            })
                                            .child("×")
                                            .tooltip(Tooltip::text(
                                                i18n::t!("agent.close_thread_tip", "key" => keymap_core::keystroke_label("cmd-w")),
                                                theme.clone(),
                                            ))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, _window, cx| {
                                                    cx.stop_propagation();
                                                    this.remove_thread(index, cx);
                                                }),
                                            ),
                                    ),
                            )
                            // 単クリック=切替 / ダブルクリック=改名モーダル（#4）。判定は押下即発火の
                            // on_mouse_down で行う: 同居する on_drag の 2px 閾値がクリック合成を握り潰し、
                            // on_click 経由だと二重クリックが取りこぼされるため（div.rs の pending_mouse_down）。
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                    if this
                                        .renaming
                                        .as_ref()
                                        .is_some_and(|(editing, _)| *editing == index)
                                    {
                                        return; // 改名中はクリックで切替やフォーカス移動をしない（入力を邪魔しない）
                                    }
                                    if event.click_count == 2 {
                                        this.start_rename(index, window, cx);
                                        return; // 改名開始時は composer へフォーカスを移さない
                                    }
                                    this.switch_thread(index, cx);
                                    this.mark_thread_viewed(index, cx); // 狙って開いた＝見た
                                    this.focus_composer(window, cx); // ⌘W が Agent に効くようフォーカスを寄せる
                                }),
                            )
                            // 右クリック = スレッドのメニュー（名前を変更 / 新しいセッションで続ける / 閉じる・O15）。
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                                    cx.stop_propagation();
                                    this.open_thread_menu(index, event.position, cx);
                                }),
                            )
                            .tooltip(Tooltip::text(
                                i18n::t!("agent.rename_thread_tip"),
                                theme.clone(),
                            ))
                            // Chrome 風ドラッグ並べ替え: タブを掴んで別タブ上で離すと順序が入れ替わる。
                            .on_drag(
                                DraggedThreadTab {
                                    index,
                                    name: tab_name,
                                    color,
                                    theme: theme.clone(),
                                },
                                |dragged, _offset, _window, cx| cx.new(|_| dragged.clone()),
                            )
                            .drag_over::<DraggedThreadTab>(move |style, _dragged, _window, _cx| {
                                style.bg(drop_highlight)
                            })
                            .on_drop(cx.listener(
                                move |this, dragged: &DraggedThreadTab, _window, cx| {
                                    this.move_thread(dragged.index, index, cx);
                                },
                            ))
                    })),
            )
            // スレッド履歴（#5・Claude 拡張風）: クリックで過去スレッド一覧 Picker を開く。
            .child(
                div()
                    .id("thread-history")
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .w(px(30.))
                    .h_full()
                    .text_color(theme.fg2)
                    .text_size(px(13.))
                    .cursor_pointer()
                    .hover(|style| style.text_color(theme.fg0).bg(theme.bg1))
                    .child("🕘")
                    .tooltip(Tooltip::text(i18n::t!("agent.history_tip"), theme.clone()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _, _window, cx| {
                            cx.emit(PanelEvent::OpenHistoryRequest)
                        }),
                    ),
            )
            .child(
                div()
                    .id("add-thread")
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .w(px(32.))
                    .h_full()
                    .text_color(theme.fg2)
                    .cursor_pointer()
                    .hover(|style| style.text_color(theme.fg0).bg(theme.bg1))
                    .child("＋")
                    .tooltip(Tooltip::text(
                        i18n::t!("agent.new_thread_tip", "key" => keymap_core::keystroke_label("cmd-shift-a")),
                        theme.clone(),
                    ))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _window, cx| this.add_thread(cx)),
                    ),
            )
            .child(self.render_tabs_view_switcher(cx))
            .child(self.render_full_screen_toggle(cx))
    }

    /// ⤢ = AI パネルの全画面（⌘⇧⏎ と同じ）。「ファイルを見ずに vibe coding」する人のための入口を
    /// キーバインドだけに隠さない。実際の切替は workspace（レイアウトの持ち主）が行う。
    fn render_full_screen_toggle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.clone();
        div()
            .id("agent-fullscreen")
            .group("agent-fullscreen")
            .flex()
            .items_center()
            .justify_center()
            .flex_none()
            .w(px(28.))
            .h_full()
            .cursor_pointer()
            .hover(|style| style.bg(theme.bg1))
            .child(
                svg()
                    .path("icons/maximize.svg")
                    .size(px(14.))
                    .text_color(theme.fg2)
                    .group_hover("agent-fullscreen", |style| style.text_color(theme.fg0)),
            )
            .tooltip(Tooltip::text(
                i18n::t!("agent.full_screen_tip", "key" => keymap_core::keystroke_label("cmd-shift-enter")),
                theme.clone(),
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_this, _, _window, cx| cx.emit(PanelEvent::ToggleFullScreenRequest)),
            )
    }

    /// スレッド表示モードを切り替える（Bar ⇄ List）。選択は **user settings.json へ保存**して
    /// 次の起動でも保つ（`default_agent` と同経路。設定画面のトグル化は後続）。
    fn set_tabs_view(&mut self, view: AgentTabsView, cx: &mut Context<Self>) {
        if self.tabs_view != view {
            self.tabs_view = view;
            if let Some(path) = settings_core::user_settings_path() {
                let value = if matches!(view, AgentTabsView::List) {
                    "list"
                } else {
                    "bar"
                };
                let result = settings_core::persist_user_value(
                    &path,
                    "agent_tabs_view",
                    serde_json::Value::String(value.to_string()),
                );
                if let Err(error) = &result {
                    eprintln!("タブ表示モードの保存に失敗: {error:#}");
                }
                self.report_settings_save(result, cx);
            }
            cx.notify();
        }
    }

    /// Bar/List を切り替える小さなトグル（explorer のビュー切替 idiom。svg は色を直接指定）。
    /// 押すと**もう一方の**モードへ（アイコンは遷移先を示す）。
    fn render_tabs_view_switcher(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.clone();
        let (icon, tip, target) = match self.tabs_view {
            AgentTabsView::Bar => (
                "icons/list.svg",
                i18n::t!("agent.view_list"),
                AgentTabsView::List,
            ),
            AgentTabsView::List => (
                "icons/columns-3.svg",
                i18n::t!("agent.view_bar"),
                AgentTabsView::Bar,
            ),
        };
        div()
            .id("tabs-view-switch")
            .group("tabs-view-switch")
            .flex()
            .items_center()
            .justify_center()
            .flex_none()
            .w(px(28.))
            .h_full()
            .cursor_pointer()
            .hover(|style| style.bg(theme.bg1))
            .child(
                svg()
                    .path(icon)
                    .size(px(14.))
                    .text_color(theme.fg2)
                    .group_hover("tabs-view-switch", |style| style.text_color(theme.fg0)),
            )
            .tooltip(Tooltip::text(tip, theme.clone()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _window, cx| this.set_tabs_view(target, cx)),
            )
    }

    /// スレッドを縦リストで見せる（List ビュー・「チャットのスペース履歴」風）。Bar と排他。
    /// ヘッダ（Σ トークン + view 切替 + ＋）＋ 色ドット/名前/トークンの行。多数ならリスト内で縦スクロール。
    /// 行クリックでアクティブ切替（下の meta/transcript が追従）。
    fn render_thread_list(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = self.theme.clone();
        let active = self.active;
        let total: u64 = self
            .threads
            .iter()
            .map(|thread| thread.tokens_used as u64)
            .sum();
        let header = div()
            .flex()
            .items_center()
            .h(px(THREAD_TABS_HEIGHT))
            .flex_none()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .px(px(10.))
                    .text_size(px(10.5))
                    .text_color(theme.fg2)
                    .child(SharedString::from(format!(
                        "Σ {:.1}k",
                        total as f32 / 1000.0
                    ))),
            )
            .child(self.render_tabs_view_switcher(cx))
            .child(
                div()
                    .id("list-add-thread")
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .w(px(32.))
                    .h_full()
                    .text_color(theme.fg2)
                    .cursor_pointer()
                    .hover(|style| style.text_color(theme.fg0).bg(theme.bg1))
                    .child("＋")
                    .tooltip(Tooltip::text(
                        i18n::t!("agent.new_thread_tip", "key" => keymap_core::keystroke_label("cmd-shift-a")),
                        theme.clone(),
                    ))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _window, cx| this.add_thread(cx)),
                    ),
            );
        let rows = self.threads.iter().enumerate().map(|(index, thread)| {
            let is_active = index == active;
            let color = thread.color;
            let group_name = SharedString::from(format!("thread-row-{index}"));
            let activity = thread.activity();
            let state_layers = thread_state_layers(
                format!("thread-row-state-{index}"),
                &theme,
                color,
                activity,
                thread
                    .done_at
                    .is_some_and(|at| at.elapsed() < attention::FINISH_FLASH),
                StateEdge::Left,
                self.window_active && !cx.reduce_motion(),
            );
            div()
                .id(("thread-row", index))
                .relative()
                .overflow_hidden()
                .group(group_name.clone())
                .flex()
                .items_center()
                .h(px(30.))
                .cursor_pointer()
                .when(is_active, |element| element.bg(theme.bg1))
                .hover(|style| style.bg(theme.bg1))
                .children(state_layers)
                // 左 2px 色バー（active のみ・UI-SPEC の選択左バー準拠）。
                .child(div().w(px(2.)).h_full().flex_none().bg(if is_active {
                    color
                } else {
                    theme.bg0
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .flex_1()
                        .min_w_0()
                        .px(px(8.))
                        .child(activity_dot(
                            ("row-dot", index),
                            8.0,
                            color,
                            thread.activity(),
                        ))
                        .child(agent_badge(&thread.agent, 14.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(px(12.5))
                                .text_color(if is_active || wants_attention(activity) {
                                    theme.fg0
                                } else {
                                    theme.fg1
                                })
                                .when(wants_attention(activity), |element| {
                                    element.font_weight(FontWeight::BOLD)
                                })
                                .child(thread.name.clone()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(10.5))
                                .text_color(theme.fg2)
                                .child(SharedString::from(format!(
                                    "{:.1}k",
                                    thread.tokens_used as f32 / 1000.0
                                ))),
                        )
                        .child(
                            div()
                                .id(("row-close", index))
                                .flex_none()
                                .px(px(3.))
                                .rounded(px(4.))
                                .text_color(theme.fg2)
                                .invisible()
                                .group_hover(group_name.clone(), |style| style.visible())
                                .cursor_pointer()
                                .hover(|style| style.text_color(theme.fg0).bg(theme.bg2))
                                .child("×")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _window, cx| {
                                        cx.stop_propagation();
                                        this.remove_thread(index, cx);
                                    }),
                                ),
                        ),
                )
                // 単クリック=切替 / ダブルクリック=改名（Bar タブと同型・#4）。
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        if this
                            .renaming
                            .as_ref()
                            .is_some_and(|(editing, _)| *editing == index)
                        {
                            return; // 改名中は入力を邪魔しない
                        }
                        if event.click_count == 2 {
                            this.start_rename(index, window, cx);
                            return;
                        }
                        this.switch_thread(index, cx);
                        this.mark_thread_viewed(index, cx); // 狙って開いた＝見た
                        this.focus_composer(window, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                        cx.stop_propagation();
                        this.open_thread_menu(index, event.position, cx);
                    }),
                )
        });
        div()
            .flex()
            .flex_col()
            .flex_none()
            .max_h(px(220.))
            .bg(theme.bg0)
            .child(header)
            .child(
                div()
                    .id("thread-list-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .overflow_y_scroll()
                    .track_scroll(&self.thread_list_scroll)
                    .children(rows),
            )
            .into_any_element()
    }

    fn current_mascot_motion(&self) -> MascotMotion {
        if cfg!(debug_assertions) {
            if let Ok(value) = std::env::var("NECODER_MASCOT") {
                if let Some(motion) = match value.as_str() {
                    "plead" => Some(MascotMotion::Plead),
                    "worry" => Some(MascotMotion::Worry),
                    "typing" => Some(MascotMotion::Typing),
                    "think" => Some(MascotMotion::Think),
                    "celebrate" => Some(MascotMotion::Celebrate),
                    "idle" => Some(MascotMotion::Idle),
                    _ => None,
                } {
                    return motion;
                }
            }
        }
        let Some(thread) = self.threads.get(self.active) else {
            return MascotMotion::Idle;
        };
        if let Some(pending) = thread.pending_permission.as_ref() {
            return if pending.since.elapsed().as_secs() >= 15 {
                MascotMotion::Worry
            } else {
                MascotMotion::Plead
            };
        }
        if thread.running {
            return if thread
                .entries
                .last()
                .is_some_and(|entry| matches!(entry, Entry::Thinking(_)))
            {
                MascotMotion::Think
            } else {
                MascotMotion::Typing
            };
        }
        if self.celebrating {
            MascotMotion::Celebrate
        } else {
            MascotMotion::Idle
        }
    }

    /// いま見ている位置の回答を求めたユーザー発話を transcript 上部に固定表示する帯。長い回答を
    /// スクロールしても「何を頼んだか」を見失わないための常設リマインダで、tail-follow で
    /// 空きがちな上部の余白も埋める。本文クリックで最新（回答の末尾）へスクロール、
    /// ▸ で全文の展開/折り畳み。上へ遡っているときは、その位置の回答を求めた古い指示を出す
    /// （最新の指示だけを出し続けると、遡った先の文脈を見失う）。設定 `agent_pinned_prompt` で
    /// 帯ごと消せる。
    ///
    /// **既定は必ず 1 行**。`truncate()` は横あふれしか畳まないので、改行を含む問いはそのまま
    /// 行数ぶん帯が伸び、下の回答を画面外へ押し出していた（2026-09-11 報告）。畳みは
    /// [`flatten_digest_line`]（先頭行 + …）で行い、展開しても [`PINNED_PROMPT_MAX_HEIGHT`] で
    /// 頭打ちにする＝帯が回答を潰さないことを構造で保証する。
    fn render_pinned_prompt(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.pinned_prompt_enabled {
            return None;
        }
        let entries = &self.threads.get(self.active)?.entries;
        let last_user = entries
            .iter()
            .rposition(|entry| matches!(entry, Entry::User(_)))?;
        let pinned_user = pinned_user_entry_index(entries, self.transcript_top_offset())?;
        let is_latest = pinned_user == last_user;
        let prompt = match &entries[pinned_user] {
            Entry::User(text) => text.clone(),
            _ => return None,
        };
        let theme = self.theme.clone();
        let color = self.active_color();
        // 展開状態は transcript の User エントリと共有する（同じ 1 発話なので別々に持たない）。
        let requested = self.is_input_expanded(pinned_user);
        let (body, foldable) = pinned_prompt_body(&prompt, requested);
        let expanded = foldable && requested;
        Some(
            div()
                .id("pinned-prompt")
                .flex_none()
                .flex()
                .items_center()
                .when(expanded, |element| element.items_start())
                .gap(px(8.))
                .px(px(12.))
                .py(px(6.))
                .bg(theme.bg1)
                .border_b_1()
                .border_color(theme.border)
                .cursor_pointer()
                .hover(|style| style.bg(theme.bg2))
                // 左の色バーはユーザー発話（transcript の User エントリ）と同じ識別色で「あなたの問い」を示す。
                .child(
                    div()
                        .flex_none()
                        .w(px(2.))
                        .h(px(14.))
                        .rounded(px(1.))
                        .bg(color.alpha(0.7)),
                )
                .children(foldable.then(|| {
                    div()
                        .id("pinned-prompt-fold")
                        .flex_none()
                        .text_size(px(9.))
                        .text_color(theme.fg2)
                        .cursor_pointer()
                        .hover(|style| style.text_color(theme.fg0))
                        .child(if expanded { "▾" } else { "▸" })
                        .tooltip(Tooltip::text(
                            if expanded {
                                i18n::t!("agent.input_collapse_tip")
                            } else {
                                i18n::t!("agent.input_expand_tip")
                            },
                            theme.clone(),
                        ))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _window, cx| {
                                cx.stop_propagation(); // 帯本体の「最新へ」を巻き込まない
                                this.toggle_input(pinned_user, cx);
                            }),
                        )
                }))
                .child(
                    div()
                        .id("pinned-prompt-body")
                        .flex_1()
                        .min_w_0()
                        .when(!expanded, |element| element.truncate()) // 1 行に省略
                        .when(expanded, |element| {
                            // 展開しても帯は伸ばし切らない。あふれはこの中でスクロールさせる。
                            element
                                .max_h(px(PINNED_PROMPT_MAX_HEIGHT))
                                .overflow_y_scroll()
                        })
                        .text_size(px(11.5))
                        .text_color(theme.fg1)
                        .child(body),
                )
                .tooltip(Tooltip::text(
                    if is_latest {
                        i18n::t!("agent.jump_to_latest")
                    } else {
                        i18n::t!("agent.jump_to_prompt")
                    },
                    theme.clone(),
                ))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _window, cx| {
                        cx.stop_propagation();
                        if is_latest {
                            this.transcript_list.scroll_to_end();
                        } else {
                            this.transcript_list.scroll_to(ListOffset {
                                item_ix: pinned_user,
                                offset_in_item: px(0.),
                            });
                        }
                        cx.notify();
                    }),
                )
                .into_any_element(),
        )
    }

    fn render_meta(&self, active: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.clone();
        let color = self.active_color();
        self.transcript_spinner
            .update(cx, |spinner, cx| spinner.set_color(color, cx));
        self.composer_spinner
            .update(cx, |spinner, cx| spinner.set_color(color, cx));
        let thread = self.threads.get(self.active);
        let (shown, max) = thread
            .map(|thread| (thread.tokens_shown, thread.tokens_max))
            .unwrap_or((0.0, 0));
        let used = shown.round().max(0.0) as u32; // 表示は補間値（カウントアップ演出）
                                                  // コンパクト（/compact）: 常に出す。押せないのは送る先の会話が無い（一度も起こしていない）時だけ。
        let can_compact = thread.is_some_and(Thread::can_compact);
        let ratio = if max == 0 {
            0.0
        } else {
            (shown / max as f32).clamp(0.0, 1.0)
        };
        let running = thread.map(|thread| thread.running).unwrap_or(false);
        // 末尾が Thinking ブロック中か（ACP の実状態）＝考える中。
        let thinking = thread
            .and_then(|thread| thread.entries.last())
            .map(|entry| matches!(entry, Entry::Thinking(_)))
            .unwrap_or(false);
        // 承認待ちに入った時刻（あれば）＝マスコットの段階演出のトリガ。
        let blocked_since = thread.and_then(|thread| {
            thread
                .pending_permission
                .as_ref()
                .map(|pending| pending.since)
        });
        // マスコットの状態: 承認待ち→祈る（15s 以上待たされたら頬に手であわあわへ段階変化）/ 考え中→考える /
        // 生成中→打鍵 / 直近成功→バンザイ / それ以外→低頻度の居眠り。
        let motion = self.current_mascot_motion();
        // 埋め込み（Fleet の作業ペイン）では列が 3 本並ぶので、この行が中身の高さを食わないよう
        // 詰める。ただし**猫は縮めすぎない** — necoder の顔で、状態（考える/打鍵/祈る）を
        // 形と動きで伝える担当でもある。46px は「3 列でも表情が読める」下限として選んだ。
        let mascot_height = if self.embedded { 46. } else { 64. };
        self.mascot.update(cx, |mascot, cx| {
            mascot.set_height(mascot_height, cx);
            mascot.set_state(motion, active, cx);
        });
        // 左のステータス行（スカスカ対策＋「何が起きてるか」）: 状態テキスト＋実行中は経過秒。
        let elapsed = running
            .then(|| thread.and_then(|thread| thread.turn_started_at))
            .flatten()
            .map(|start| start.elapsed().as_secs());
        let (status_text, status_dim) = if blocked_since.is_some() {
            (i18n::t!("agent.state_blocked"), false)
        } else if running {
            (
                if thinking {
                    i18n::t!("agent.thinking")
                } else {
                    i18n::t!("agent.generating")
                },
                false,
            )
        } else if self.celebrating {
            (i18n::t!("agent.celebrate"), false)
        } else {
            (i18n::t!("agent.idle"), true)
        };
        let status_row = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .text_color(if status_dim { theme.fg2 } else { color })
                    .child(status_text),
            )
            .when_some(elapsed, |element, secs| {
                element.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme.fg2)
                        .font_family(ui::code_font(cx))
                        .child(human_elapsed(secs)),
                )
            });

        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(if self.embedded { 4. } else { 7. }))
            .flex_none()
            .bg(theme.bg1)
            .border_b_1()
            .border_color(theme.border)
            .text_size(px(11.))
            .text_color(theme.fg1)
            .child(status_row)
            .child(div().flex_1())
            // ローディング・マスコット（考=考える/生成=打鍵/成功=バンザイ/待機=うとうと）。
            // 非アクティブ時は静止＝再描画ゼロ（見てない間は 0%）。トークン真横に。
            .child(
                self.mascot.clone().cached(
                    StyleRefinement::default()
                        .w(px(mascot_height * 60.0 / 72.0))
                        .h(px(mascot_height)),
                ),
            )
            // トークンは常時可視（Zed+ACP で見えなかった痛点）
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    // 右側クラスタを固定幅にする。値の桁数や compact ボタンの出没で、左隣の猫が
                    // 一瞬横へ跳ねると親 surface 全体の再配置を招くため、全スロットを常時確保する。
                    // 64（メーター）+7+72（トークン）+7+64（/compact チップ）。
                    .w(px(214.))
                    .flex_none()
                    .child(
                        div()
                            .w(px(64.))
                            .h(px(4.))
                            .rounded(px(2.))
                            .bg(theme.bg3)
                            .overflow_hidden()
                            .child(div().h_full().w(px(64.0 * ratio)).bg(color)),
                    )
                    .child(
                        div()
                            .w(px(72.))
                            .flex_none()
                            .text_size(px(10.5))
                            .text_color(theme.fg2)
                            .font_family(ui::code_font(cx))
                            .child(format!("{}/{}", human_tokens(used), human_tokens(max))),
                    )
                    // コンパクト（/compact）ボタン: トークンの真横に**常時**。実行中は押すとキューに積む
                    // （composer の送信と同じ作法）。会話がまだ無いスレッドでは押せない形（薄く・カーソル無し）。
                    // アイコンではなく文字チップ。縮小アイコン（minimize.svg）は「何が起きるか」が
                    // 読めず不評だったため、送るコマンド名そのものを出す（送信待ちのチップと同じ様式）。
                    .child({
                        let theme = theme.clone();
                        let tip = if !can_compact {
                            i18n::t!("agent.compact_none_tip")
                        } else if running {
                            i18n::t!("agent.compact_queued_tip")
                        } else {
                            i18n::t!("agent.compact_tip")
                        };
                        div()
                            .id("compact-context")
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_none()
                            .w(px(64.))
                            .h(px(18.))
                            .rounded(px(5.))
                            .border_1()
                            .border_color(theme.border)
                            .text_size(px(10.5))
                            .text_color(if can_compact { theme.fg1 } else { theme.fg2 })
                            .font_family(ui::code_font(cx))
                            .child(SharedString::from(i18n::t!("agent.compact")))
                            .tooltip(Tooltip::text(tip, theme.clone()))
                            .when(can_compact, |chip| {
                                chip.cursor_pointer()
                                    .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _window, cx| {
                                            this.compact_context(cx)
                                        }),
                                    )
                            })
                            .into_any_element()
                    }),
            )
    }

    /// エージェントの実行プラン（`SessionUpdate::Plan`）を transcript 上部の**常設**
    /// チェックリストとして描く（M12-9・VSCode Claude Code 拡張踏襲）。
    /// ● = 進行中（スレッド色）/ ☒ = 完了 / ☐ = 未着手。プランが無ければ何も出さない。
    fn render_plan(&self) -> Option<gpui::AnyElement> {
        let thread = self.threads.get(self.active)?;
        if thread.plan.is_empty() {
            return None;
        }
        let theme = self.theme.clone();
        let color = thread.color;
        let total = thread.plan.len();
        let done = thread
            .plan
            .iter()
            .filter(|item| item.status == PlanStatus::Completed)
            .count();
        let header = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(10.))
                    .text_color(theme.fg2)
                    .child(i18n::t!("agent.todos").to_string()),
            )
            .child(
                div()
                    .text_size(px(10.))
                    .text_color(theme.fg2)
                    .child(format!("{done}/{total}")),
            );
        let mut list = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(3.))
            .px(px(12.))
            .py(px(7.))
            .bg(theme.bg1)
            .border_b_1()
            .border_color(theme.border)
            .child(header);
        for item in &thread.plan {
            let (mark, mark_color, text_color) = match item.status {
                PlanStatus::Completed => ("☒", theme.fg2, theme.fg2),
                PlanStatus::InProgress => ("●", color, theme.fg0),
                PlanStatus::Pending => ("☐", theme.fg2, theme.fg1),
            };
            list = list.child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .text_size(px(11.5))
                    .child(div().flex_none().text_color(mark_color).child(mark))
                    .child(div().text_color(text_color).child(item.content.clone())),
            );
        }
        Some(list.into_any_element())
    }

    /// 「最新へ」ボタン（transcript を遡って読んでいる間だけ右下に浮かべる・出現時フェード＋せり上がり）。
    /// エージェントがどんどん進んで下に新着が溜まった時に、1 タップで最下部（最新）へ戻す。底に居る時は出さない。
    /// 判定は `FollowMode::Tail` の末尾追従と同じ `ListState` の状態を読む。
    fn render_jump_to_latest(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        // 底から十分離れている閾（follow の 60px より広め＝ヒステリシスで出没のチラつきを防ぐ）。
        let _scrolled_up_threshold = px(140.);
        // ListState は可変高項目の tail-follow 状態を保持する。ユーザーが底から離れた時だけ出す。
        let scrolled_up = self.transcript_list.is_scrolled_to_end() == Some(false);
        if !scrolled_up {
            return None;
        }
        let theme = self.theme.clone();
        Some(
            div()
                .absolute()
                .bottom(px(12.))
                // 上（前の指示へ）ボタンの左隣の固定スロット。上ボタンが端で不動なので、
                // このボタンが出没しても上ボタンは動かない。
                .right(px(50.))
                .child(
                    // 色は識別に集約する規律に従い、ボタン自体は中立色（bg2/border/fg1）。ホバーで少し持ち上げる。
                    div()
                        .id("jump-to-latest")
                        .size(px(30.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(theme.bg2)
                        .border_1()
                        .border_color(theme.border)
                        .shadow(vec![gpui::BoxShadow::new(
                            px(0.),
                            px(3.),
                            gpui::hsla(0., 0., 0., 0.35),
                        )
                        .blur_radius(px(10.))])
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                        // 上ボタンの「↑」と対にした素の下矢印。DL アイコン（arrow-down-to-line）は
                        // ダウンロードに見えて紛らわしいため、テキスト矢印で最新へ戻る意味を素直に表す。
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg1)
                        .child("↓")
                        .tooltip(Tooltip::text(
                            i18n::t!("agent.jump_to_latest"),
                            theme.clone(),
                        ))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _window, cx| {
                                cx.stop_propagation(); // transcript のドラッグ選択開始と二重発火しない
                                this.transcript_list.scroll_to_end();
                                cx.notify();
                            }),
                        ),
                )
                .with_animation(
                    "jump-to-latest-in",
                    Animation::new(std::time::Duration::from_millis(140))
                        .with_easing(gpui::ease_out_quint()),
                    |element, delta| {
                        element
                            .opacity(delta)
                            .bottom(px(12.0 - 6.0 * (1.0 - delta)))
                    },
                )
                .into_any_element(),
        )
    }

    /// message rail（O17）: transcript の右端の細い帯に、ユーザーの発話ごとの印を並べる。印を押すと
    /// その発話へ飛び、乗せると発話の頭が出る。いま読んでいる指示の印だけスレッド色（選択の印）。
    /// 位置はエントリの並びで割った近似（高さは測らない）。下の浮かぶボタンの上で止める。
    fn render_message_rail(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let thread = self.threads.get(self.active)?;
        let marks = message_rail_marks(&thread.entries, self.transcript_top_item());
        if marks.is_empty() {
            return None;
        }
        let theme = self.theme.clone();
        let color = thread.color;
        let mut rail = div()
            .absolute()
            .top(px(10.))
            .bottom(px(56.))
            .right(px(2.))
            .w(px(12.));
        for mark in marks {
            let preview = match thread.entries.get(mark.entry) {
                Some(Entry::User(text)) => flatten_digest_line(text),
                _ => SharedString::default(),
            };
            let entry = mark.entry;
            rail = rail.child(
                div()
                    .id(("message-rail", entry))
                    .absolute()
                    .top(relative(mark.position))
                    .right(px(0.))
                    .w(px(12.))
                    .h(px(7.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .cursor_pointer()
                    .group("message-rail-mark")
                    .child(
                        div()
                            .w(px(8.))
                            .h(px(3.))
                            .rounded(px(1.))
                            .bg(if mark.current {
                                color
                            } else {
                                theme.fg2.alpha(0.5)
                            })
                            .group_hover("message-rail-mark", |style| style.bg(theme.fg0)),
                    )
                    .tooltip(Tooltip::text(preview, theme.clone()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _window, cx| {
                            cx.stop_propagation();
                            this.transcript_list.scroll_to(ListOffset {
                                item_ix: entry,
                                offset_in_item: px(0.),
                            });
                            cx.notify();
                        }),
                    ),
            );
        }
        Some(rail.into_any_element())
    }

    /// 「前の指示へ」ボタン。長いツール出力や回答を、ユーザー発話単位で一気に遡る。
    fn render_jump_to_previous_user(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let entries = &self.threads.get(self.active)?.entries;
        let target = previous_user_entry_index(entries, self.transcript_top_item());
        target?;

        // 常に右端（14px）固定。連打で前の指示へ遡る間、下ボタンの出没でこのボタンが
        // 横にずれてカーソルから逃げないようにする（下ボタンは左隣の 50px スロットへ出す）。
        let theme = self.theme.clone();
        Some(
            div()
                .absolute()
                .bottom(px(12.))
                .right(px(14.))
                .child(
                    div()
                        .id("jump-to-previous-user")
                        .size(px(30.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(theme.bg2)
                        .border_1()
                        .border_color(theme.border)
                        .shadow(vec![gpui::BoxShadow::new(
                            px(0.),
                            px(3.),
                            gpui::hsla(0., 0., 0., 0.35),
                        )
                        .blur_radius(px(10.))])
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg1)
                        .child("↑")
                        .tooltip(Tooltip::text(
                            i18n::t!("agent.jump_to_previous_user"),
                            theme,
                        ))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _window, cx| {
                                cx.stop_propagation();
                                this.jump_to_previous_user_entry(cx);
                            }),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_transcript(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.clone();
        if self.active_thread_running() {
            // 生成中の本文が今フレーム描かれる＝タイプライタを進め、描画時刻を記録する
            // （非表示になったら ticker がこの時刻の古さを見て即全開示する）。
            self.sync_live_reveal(false, self.window_active && !cx.reduce_motion(), cx);
            self.live_rendered_at = Some(std::time::Instant::now());
        }
        // 可変高 ListState は可視範囲だけ request_layout/prepaint/paint する。件数の差分だけ splice し、
        // 既に測った過去 Entry の高さとスクロール位置は保持する。
        let item_count = self.transcript_item_count();
        let previous_count = self.transcript_list.item_count();
        if item_count > previous_count {
            self.transcript_list
                .splice(previous_count..previous_count, item_count - previous_count);
        } else if item_count < previous_count {
            self.transcript_list.splice(item_count..previous_count, 0);
        }
        if self.active_thread_running() {
            let last = item_count.saturating_sub(1);
            self.transcript_list.remeasure_items(last..item_count);
        }
        // 選択リージョンは可視 Entry だけをフレーム毎に作り直す。巨大 transcript でも offscreen の
        // StyledText/TextLayout を構築しない（ドラッグ選択は現在のビューポート内を対象にする）。
        self.transcript_regions.borrow_mut().clear();
        self.styled_text_cache.borrow_mut().occurrences.clear();
        div()
            .id("agent-transcript")
            .track_focus(&self.transcript_focus)
            .flex_1()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(theme.bg1)
            // リンクの上だけ指差し（範囲は行内の一部なので hitbox では表せない = hover 状態で切替）。
            .cursor(if self.hovered_link.is_some() {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            })
            // List 自身がスクロール位置の更新後にこの View へ notify する。
            // 浮遊ボタンもその描画で更新されるので、親からの重複通知は不要。
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(Self::on_transcript_mouse_down),
            )
            // リンクの上の右クリック = 開き方のメニュー（Finder で表示・パスをコピー等）。
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                    if this.open_link_menu_at(event.position, cx) {
                        cx.stop_propagation();
                    }
                }),
            )
            // move は root 側で拾う（`on_mouse_move` は hover 中しか発火せず、composer 上へ
            // 引っ張った途端に途切れるため。composer リサイズと同じ作法）。
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_transcript_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_transcript_mouse_up))
            .children(self.render_transcript_search(cx))
            .child(if self.chat_is_empty() {
                // まだ何も話していないチャット: 何が起きるかを 3 行で（`docs/CHAT.md` §4.3）。
                self.render_chat_empty().into_any_element()
            } else {
                list(
                    self.transcript_list.clone(),
                    cx.processor(Self::render_transcript_item),
                )
                .flex_1()
                .into_any_element()
            })
    }

    fn render_transcript_item(
        &mut self,
        index: usize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        // このエントリの中で積むリージョンの id を先頭へ戻す（同じエントリを二度描いても同じ id）。
        self.transcript_region_cursor.set(RegionId {
            item: index,
            sub: 0,
        });
        let theme = self.theme.clone();
        let color = self.active_color();
        let Some(thread) = self.threads.get(self.active) else {
            return div()
                .h(px(180.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.5))
                .text_color(theme.fg2)
                .child(SharedString::from(
                    i18n::t!("agent.empty", "key" => keymap_core::keystroke_label("cmd-shift-a")),
                ))
                .into_any_element();
        };
        let entry_count = thread.entries.len();
        if index >= entry_count {
            let digest = thread
                .live_digest()
                .unwrap_or_else(|| SharedString::from(i18n::t!("agent.running_thinking")));
            return div()
                .px(px(12.))
                .pt(px(6.))
                .pb(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(12.5))
                .text_color(theme.fg2)
                .child(
                    self.transcript_spinner
                        .clone()
                        .cached(StyleRefinement::default().size(px(14.))),
                )
                .child(digest)
                .into_any_element();
        }

        let live_stream = index + 1 == entry_count
            && thread.running
            && matches!(thread.entries[index], Entry::Agent(_) | Entry::Thinking(_));
        let entry = &thread.entries[index];
        // サブエージェントの手順は親の Step の中に畳んで描く（O17）。自分の行は高さ 0。
        if matches!(
            entry,
            Entry::Step {
                parent: Some(_),
                ..
            }
        ) {
            return div().into_any_element();
        }
        let rendered_entry = self.render_entry(index, entry, color, live_stream, cx);
        // 長い入力だけ「畳む/開く」を出す（他のエントリ種別はそれぞれ自前のヘッダで畳める）。
        let foldable_input = match entry {
            Entry::User(text) => user_entry_foldable(text),
            Entry::AutoPrompt(auto) => user_entry_foldable(&auto.text),
            _ => false,
        };
        let input_expanded = self.is_input_expanded(index);
        let fold_button = foldable_input.then(|| {
            div()
                .id(("entry-fold", index))
                .size(px(ENTRY_CONTROL_SIZE))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.bg2)
                .text_size(px(11.))
                .text_color(theme.fg2)
                .cursor_pointer()
                .hover(|style| style.text_color(theme.fg0).bg(theme.bg3))
                .child(if input_expanded { "▾" } else { "▸" })
                .tooltip(Tooltip::text(
                    if input_expanded {
                        i18n::t!("agent.input_collapse_tip")
                    } else {
                        i18n::t!("agent.input_expand_tip")
                    },
                    theme.clone(),
                ))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _window, cx| {
                        cx.stop_propagation();
                        this.toggle_input(index, cx);
                    }),
                )
        });
        // 28px 角。padding 由来の 18x14px だと狙って押せず、22px でも「小さい」の指摘が続いた。
        // transcript の本文に重ねて出すので、枠 1px で押せる範囲を輪郭として示す。
        let copy_button = div()
            .id(("entry-copy", index))
            .size(px(ENTRY_CONTROL_SIZE))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.bg2)
            .text_size(px(15.))
            .text_color(theme.fg2)
            .cursor_pointer()
            .hover(|style| style.text_color(theme.fg0).bg(theme.bg3))
            .child("⧉")
            .tooltip(Tooltip::text(i18n::t!("agent.copy_tip"), theme))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _window, cx| {
                    cx.stop_propagation();
                    if let Some(entry) = this
                        .threads
                        .get(this.active)
                        .and_then(|thread| thread.entries.get(index))
                    {
                        cx.write_to_clipboard(ClipboardItem::new_string(entry_plain_text(entry)));
                    }
                }),
            );
        // hover 中だけ右上に出す操作列（畳む → コピーの順）。
        let controls = div()
            .absolute()
            .top(px(0.))
            .right(px(0.))
            .invisible()
            .group_hover("transcript-entry", |style| style.visible())
            .flex()
            .items_center()
            .gap(px(4.))
            .children(fold_button)
            .child(copy_button);
        div()
            .px(px(12.))
            .pt(if index == 0 { px(12.) } else { px(0.) })
            .pb(px(13.))
            .child(
                div()
                    .relative()
                    .group("transcript-entry")
                    .child(rendered_entry)
                    .child(controls)
                    .with_animation(
                        ("transcript-entry", index),
                        Animation::new(std::time::Duration::from_millis(200)),
                        |element, delta| element.opacity(delta),
                    ),
            )
            .into_any_element()
    }

    fn render_entry(
        &self,
        index: usize,
        entry: &Entry,
        color: Hsla,
        live_stream: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = &self.theme;
        match entry {
            // `!` で人が走らせたコマンド（#37・`shell.rs`）。
            Entry::Shell(run) => self.render_shell_entry(index, run, cx),
            // necoder の知らせ（`auto_prompt.rs`）: 人の発話と分けた灰色のカード。
            Entry::AutoPrompt(auto) => self.render_auto_prompt_entry(index, auto, cx),
            // 会話の区切り（O15）: 細い罫線に挟んだ一言。色は中立（識別色を使わない＝UI-SPEC §1.3）。
            Entry::Notice(text) => div()
                .flex()
                .items_center()
                .gap(px(8.))
                .py(px(2.))
                .child(div().flex_1().h(px(1.)).bg(theme.border))
                .child(
                    div()
                        .flex_none()
                        .max_w(px(360.))
                        .text_size(px(11.))
                        .text_color(theme.fg2)
                        .child(text.clone()),
                )
                .child(div().flex_1().h(px(1.)).bg(theme.border))
                .into_any_element(),
            // checkpoint 行（⟲ この時点へ戻す・M12-2）。クリックで blob から全ファイルを書き戻す。
            Entry::Checkpoint { id, label } => {
                let checkpoint_id = *id;
                div()
                    .id(("checkpoint-row", checkpoint_id as usize))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .px(px(9.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(color.alpha(0.35))
                    .cursor_pointer()
                    .hover(|style| style.bg(color.alpha(0.10)))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(11.))
                            .text_color(color)
                            .child("⟲"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(11.))
                            .text_color(theme.fg2)
                            .child(SharedString::from(
                                i18n::t!("agent.checkpoint_row", "label" => label),
                            )),
                    )
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |panel, _, _window, cx| {
                            panel.restore_checkpoint(checkpoint_id, cx)
                        }),
                    )
                    .into_any_element()
            }
            // 長い入力は既定で折り畳む（先頭 8 行 + 「全 N 行」チップ）。展開状態は
            // 右上の操作ボタンとこのチップの両方から切り替わる。
            Entry::User(text) => {
                let foldable = user_entry_foldable(text);
                let expanded = !foldable || self.is_input_expanded(index);
                let shown = if expanded {
                    text.clone()
                } else {
                    user_entry_preview(text)
                };
                let mut column = div()
                    .flex_1()
                    .min_w_0() // flex 子の折り返しを許可（はみ出し防止）
                    .px(px(11.))
                    .py(px(8.))
                    .text_size(px(self.transcript_font_sizes.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg0)
                    .child(self.selectable_text(shown, cx));
                if foldable && !expanded {
                    column =
                        column.child(self.render_input_fold_chip(index, text.lines().count(), cx));
                }
                div()
                    .flex()
                    .items_stretch()
                    .rounded(px(7.))
                    .overflow_hidden()
                    .bg(theme_core::ThemeToken::ChatUserBg.effective(theme))
                    .border_1()
                    .border_color(theme.border)
                    .child(div().w(px(2.)).flex_none().bg(color.alpha(0.65)))
                    .child(column)
                    .into_any_element()
            }
            // 思考ブロック（Claude Code 風・印っぽく）: 既定は折り畳み（✳ Thought + 1 行プレビュー）で
            // クリックでいつでも全文展開。**生成中も自動展開しない** — 自動展開すると本文へ切り替わる
            // 瞬間に畳まれ、その行数ぶん transcript が下へ跳ねる（2026-09-17）。生成中は同じ高さのまま
            // プレビューを「いま書いている末尾」にして動きを見せる。展開はユーザーの操作だけで決まり、
            // 生成中に開いたものは完了後も開いたまま。ここでは独立した無限 pulse を増やさない。
            Entry::Thinking(text) => {
                let live = live_stream;
                let expanded = self.is_thought_expanded(index);
                let star = if live {
                    div()
                        .flex_none()
                        .text_color(color)
                        .child("✳")
                        .into_any_element()
                } else {
                    div()
                        .flex_none()
                        .text_color(color.alpha(0.7))
                        .child("✳")
                        .into_any_element()
                };
                let header = div()
                    .id(("thinking-header", index))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .cursor_pointer()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color.alpha(0.85))
                    .child(star)
                    .child(if live { "Thinking…" } else { "Thought" })
                    .child(
                        div()
                            .text_size(px(8.))
                            .text_color(theme.fg2)
                            .child(if expanded { "▾" } else { "▸" }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _window, cx| {
                            cx.stop_propagation();
                            this.toggle_thought(index, cx);
                        }),
                    );
                let mut column = div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap(px(3.))
                    .pl(px(11.))
                    .child(header);
                if expanded {
                    // 生成中も完了後も同じ選択可能パス。生成中は reveal 分の接頭辞だけ見せる。
                    let shown = if live {
                        revealed_prefix(text, self.live_reveal)
                    } else {
                        text.clone()
                    };
                    let body = self.push_selectable(shown, Vec::new(), cx);
                    column = column.child(
                        div()
                            .text_size(px(11.5))
                            .italic()
                            .text_color(theme.fg2)
                            .child(body),
                    );
                } else {
                    column = column.child(
                        div()
                            .text_size(px(11.))
                            .italic()
                            .text_color(theme.fg2)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(if live {
                                thought_live_preview(&revealed_prefix(text, self.live_reveal))
                            } else {
                                thought_preview(text)
                            }),
                    );
                }
                div()
                    .flex()
                    .items_stretch()
                    .child(div().w(px(2.)).flex_none().bg(color.alpha(0.45)))
                    .child(column)
                    .into_any_element()
            }
            Entry::Step {
                id,
                tool,
                args,
                result,
                result_lines,
                diffs,
                parent,
                ..
            } => {
                let result_language = infer_language_from_tool_argument(args.as_ref())
                    .or_else(|| infer_language_from_tool_argument(tool.as_ref()));
                let args_language = args
                    .contains('\n')
                    .then(|| infer_language_from_tool_argument(tool.as_ref()))
                    .flatten();
                // Claude の Write/Edit はタイトル自体にパスを載せる（`Write /very/long/path`）ので、
                // 同じパスを args としてもう一度出さない（同じ文字列が 1 行に 2 回並ぶのを防ぐ）。
                let show_args = !args.is_empty() && !tool.contains(args.as_ref());
                // 長い/複数行の引数（Bash のコマンド等）は既定で 1 行に畳み、クリックで展開する
                // （結果 ⎿ と同じ流儀）。短いパス・短いコマンドはそのまま見せる。
                let args_collapsible = show_args
                    && (args.contains('\n') || args.chars().count() > STEP_ARGS_COLLAPSE_MIN_CHARS);
                // ツール名もパスも長さの上限が無い（エージェント任せ）。**必ずパネル内に収める**ため、
                // 「残りを取って折返す」役を 1 行にちょうど 1 つだけ置く（= `flex_1` + `min_w_0`。
                // モジュール冒頭「伸縮テキストの作法」）。短いツール名かつ折り畳み不要な引数の時だけ
                // パスをその直後に並べる（折り畳む引数は下の専用行へ回す）。
                let inline_args = show_args
                    && !args_collapsible
                    && tool.chars().count() <= STEP_TITLE_INLINE_MAX_CHARS;
                let title = if inline_args {
                    div().flex_none() // 自然幅＝パスがタイトルの直後に来る
                } else {
                    div().flex_1().min_w_0() // 残り全幅を取って折返す
                };
                let mut body = div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            // baseline 揃えだとパスが折返した時にツール名が 1 行ぶん沈む（⏺ とズレる）。
                            .items_start()
                            .gap(px(6.))
                            .child(
                                title
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg0)
                                    .child(self.selectable_text(tool.clone(), cx)),
                            )
                            .when(inline_args, |element| {
                                element.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font_family(ui::code_font(cx))
                                        .text_size(px(11.))
                                        .text_color(theme.fg2)
                                        .child(self.linked_text(args.clone(), cx)),
                                )
                            }),
                    );
                // 引数を専用行で出す（inline に収めなかった場合）。
                if show_args && !inline_args {
                    if args_collapsible {
                        // 長い/複数行コマンドは ▸ + 1 行プレビューに畳み、クリックで全文展開。
                        let expanded = self.is_args_expanded(index);
                        let header = div()
                            .id(("step-args", index))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .cursor_pointer()
                            .font_family(ui::code_font(cx))
                            .text_size(px(11.))
                            .text_color(theme.fg2)
                            .child(div().flex_none().text_size(px(8.)).child(if expanded {
                                "▾"
                            } else {
                                "▸"
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(step_args_preview(tool.as_ref(), args.as_ref())),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _window, cx| {
                                    cx.stop_propagation();
                                    this.toggle_args(index, cx);
                                }),
                            );
                        let mut column = div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .gap(px(3.))
                            .child(header);
                        if expanded {
                            column = column.child(
                                div()
                                    .min_w_0()
                                    .font_family(ui::code_font(cx))
                                    .text_size(px(11.))
                                    .text_color(theme.fg2)
                                    .child(self.push_selectable(
                                        args.clone(),
                                        self.syntax_highlights(args_language, args.as_ref()),
                                        cx,
                                    )),
                            );
                        }
                        body = body.child(column);
                    } else {
                        // 長いツール名 + 別のパス＝1 行に収まらない。パスは次の行へ落とす（横に切らない）。
                        body = body.child(
                            div().flex().child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(ui::code_font(cx))
                                    .text_size(px(11.))
                                    .text_color(theme.fg2)
                                    .child(self.linked_text(args.clone(), cx)),
                            ),
                        );
                    }
                }
                // Edit 系: before/after 差分を transcript にインライン表示（権限カードと同じ描画を再利用）。
                for diff in diffs {
                    body = body.child(render_diff(diff, &theme, ui::code_font(cx)));
                }
                // 書かれたのが単体でプレビューできる物（HTML / Markdown）なら、1 クリックで
                // プレビュー表示へ。判定は**構造化されたパス**（差分のパス）+ 実在 + 拡張子で、
                // ツールの文言は解析しない（`docs/CHAT.md` §3.3）。
                if let Some(path) = self.step_preview_path(diffs) {
                    body = body.child(self.render_preview_chip(index, path, &theme, cx));
                }
                // Bash/Read 等: 出力を ⎿ 行で（cap_output で両端 100 行に丸め済み）。長い出力は
                // 既定で折り畳み、要約行クリックで展開する（コード読み込みの結果で transcript が
                // 流れないように・Thinking と同じ流儀）。
                if let Some(result) = result {
                    // 要約に出すのは**丸める前**の行数。載せている本文から数え直すと、
                    // 2000 行の出力が「201 行」に見えて、畳みが実際より小さく嘘をつく。
                    let shown_lines = result.lines().count().max(1);
                    let line_count = (*result_lines).max(shown_lines);
                    let collapsible = shown_lines > STEP_COLLAPSE_MIN_LINES
                        || result.len() > STEP_COLLAPSE_MIN_BYTES;
                    let expanded = self.is_step_expanded(index);
                    // result 全体を 1 region に保ち、複数行コピー時の改行を原文どおりにする。
                    let mut row = div()
                        .flex()
                        .items_start()
                        .gap(px(4.))
                        .pt(px(3.))
                        .font_family(ui::code_font(cx))
                        .text_size(px(11.))
                        .text_color(theme.fg2)
                        .child(div().flex_none().child("⎿"));
                    if collapsible {
                        let header = div()
                            .id(("step-result", index))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .cursor_pointer()
                            .child(div().flex_none().text_size(px(8.)).child(if expanded {
                                "▾"
                            } else {
                                "▸"
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(step_result_summary(result.as_ref(), line_count)),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _window, cx| {
                                    cx.stop_propagation();
                                    this.toggle_step(index, cx);
                                }),
                            );
                        let mut column = div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .gap(px(3.))
                            .child(header);
                        if expanded {
                            column = column.child(div().min_w_0().child(self.push_selectable(
                                result.clone(),
                                self.syntax_highlights(result_language, result.as_ref()),
                                cx,
                            )));
                        }
                        row = row.child(column);
                    } else {
                        row = row.child(div().flex_1().min_w_0().child(self.push_selectable(
                            result.clone(),
                            self.syntax_highlights(result_language, result.as_ref()),
                            cx,
                        )));
                    }
                    body = body.child(row);
                }
                // Task / Agent ツール: 走らせたサブエージェントの手順をこの下に畳む（O17）。
                if let Some(step_id) = id {
                    body = body.children(self.render_subagent_steps(index, step_id, color, cx));
                }
                div()
                    .flex()
                    .gap(px(8.))
                    .text_size(px(12.5))
                    // テーマが手順の面（chat_step_bg）を決めた時だけ塗る。既定は塗らない＝従来の見た目。
                    // サブエージェントの手順（親の手順の中に畳む行）は親の面の中にあるので塗らない。
                    .when_some(
                        theme.chat_step_bg.filter(|_| parent.is_none()),
                        |element, background| {
                            element
                                .bg(background)
                                .rounded(px(7.))
                                .px(px(10.))
                                .py(px(6.))
                        },
                    )
                    .child(div().flex_none().text_color(claude_bullet()).child("⏺"))
                    .child(body)
                    .into_any_element()
            }
            // 生成中も完了後も同じ選択可能 Markdown パス（Zed の Markdown.selection 相当の一本化・
            // 2026-08-26）。生成中は reveal 分の接頭辞だけ描き、タイプライタの演出を出す。
            Entry::Agent(text) => {
                let shown = if live_stream {
                    hold_back_partial_table_delimiter(revealed_prefix(text, self.live_reveal))
                } else {
                    text.clone()
                };
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap(px(6.))
                    .text_size(px(self.transcript_font_sizes.1))
                    .text_color(theme.fg0)
                    // テーマが回答の面（chat_agent_bg）を決めた時だけ塗る。既定は塗らない＝従来の見た目。
                    .when_some(theme.chat_agent_bg, |element, background| {
                        element
                            .bg(background)
                            .rounded(px(7.))
                            .px(px(10.))
                            .py(px(6.))
                    })
                    .children(self.render_markdown(index, shown.as_ref(), cx))
                    .into_any_element()
            }
        }
    }

    /// 親の Step（`index`・`step_id`）の下に畳むサブエージェントの手順（O17）。手順が無ければ None。
    /// 畳んでいる間は「▸ サブエージェント · N 手順  最新の手順」の 1 行（動いている間の進み具合）。
    /// 開くと手順を細い縦線の内側に届いた順で並べる（手順の中の結果・差分の畳みはそれぞれの行の物）。
    fn render_subagent_steps(
        &self,
        index: usize,
        step_id: &SharedString,
        color: Hsla,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let thread = self.threads.get(self.active)?;
        let children = subagent_step_indices(&thread.entries, index, step_id);
        let latest = match thread.entries.get(*children.last()?)? {
            Entry::Step { tool, .. } => flatten_digest_line(tool),
            _ => SharedString::default(),
        };
        let theme = &self.theme;
        let expanded = self.is_subagent_expanded(index);
        let header = div()
            .id(("subagent-steps", index))
            .flex()
            .items_center()
            .gap(px(5.))
            .pt(px(2.))
            .cursor_pointer()
            .text_size(px(11.))
            .text_color(theme.fg2)
            .hover(|style| style.text_color(theme.fg0))
            .child(
                div()
                    .flex_none()
                    .text_size(px(8.))
                    .child(if expanded { "▾" } else { "▸" }),
            )
            .child(div().flex_none().child(SharedString::from(i18n::t!(
                "agent.subagent_steps",
                "count" => children.len()
            ))))
            .when(!expanded, |row| {
                row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .font_family(ui::code_font(cx))
                        .child(latest),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _window, cx| {
                    cx.stop_propagation();
                    this.toggle_subagent_steps(index, cx);
                }),
            );
        let mut section = div().flex().flex_col().gap(px(6.)).child(header);
        if expanded {
            let mut steps = div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .pl(px(10.))
                .border_l_1()
                .border_color(theme.border);
            for child in children {
                if let Some(entry) = thread.entries.get(child) {
                    steps = steps.child(self.render_entry(child, entry, color, false, cx));
                }
            }
            section = section.child(steps);
        }
        Some(section.into_any_element())
    }

    /// markdown の 1 ブロック（本文 + インライン装飾）を、リンク検出つきで積む。
    fn push_markdown_text(
        &self,
        text: String,
        spans: &[markdown::Span],
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let links = self.transcript_links(&text, spans);
        let highlights =
            gpui::combine_highlights(self.md_highlights(spans), self.link_highlights(&links))
                .collect();
        self.push_selectable_with_links(text.into(), highlights, links, cx)
    }

    /// markdown テキストをブロック列（GPUI 要素）へ描く。各ブロック = 1 選択リージョン（M13。
    /// 表はセル毎）で、装飾は `combine_highlights` で選択背景と安全に合成される。インラインコードは
    /// mono 不可（`HighlightStyle` に font-family が無い）ため syn-mac 色 + 薄背景で表す。引用装飾は後続。
    fn render_markdown(
        &self,
        entry_index: usize,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let theme = &self.theme;
        let blocks = self.markdown_cache.borrow_mut().parse(text);
        blocks
            .iter()
            .cloned()
            .enumerate()
            .map(|(block_index, block)| match block {
                markdown::Block::Heading { level, text, spans } => {
                    let size = self.transcript_font_sizes.1
                        + match level {
                            1 => 3.5,
                            2 => 2.0,
                            3 => 1.0,
                            _ => 0.0,
                        };
                    div()
                        .pt(px(2.))
                        .text_size(px(size))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg0)
                        .child(self.push_markdown_text(text, &spans, cx))
                        .into_any_element()
                }
                markdown::Block::Paragraph { text, spans } => div()
                    .child(self.push_markdown_text(text, &spans, cx))
                    .into_any_element(),
                markdown::Block::Code { lang, text } => {
                    let language = lang.as_deref().and_then(lang::LanguageId::from_name);
                    let total_lines = text.lines().count();
                    let collapsible = total_lines > CODE_COLLAPSE_MIN_LINES;
                    let expanded = self.is_code_expanded(entry_index, block_index);
                    // 長いコードは既定で先頭 CODE_COLLAPSE_HEAD_LINES 行だけ見せ、残りはトグルで開く。
                    let shown_text: SharedString = if !collapsible || expanded {
                        text.clone().into()
                    } else {
                        text.lines()
                            .take(CODE_COLLAPSE_HEAD_LINES)
                            .collect::<Vec<_>>()
                            .join("\n")
                            .into()
                    };
                    let highlights = self.syntax_highlights(language, shown_text.as_ref());
                    // コードブロック単位のコピー（hover で右上に出る）。畳んでいても**全文**を取る。
                    // エントリ右上の ⧉ と重ならないよう、こちらはブロックの内側の右上に置く。
                    let copy_source = text.clone();
                    let copy_button = div()
                        .id(("code-copy", entry_index * 256 + block_index))
                        .absolute()
                        .top(px(4.))
                        .right(px(4.))
                        .invisible()
                        .group_hover("code-block", |style| style.visible())
                        .size(px(22.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(5.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.bg1)
                        .font_family(ui::ui_font(cx))
                        .text_size(px(12.5))
                        .text_color(theme.fg2)
                        .cursor_pointer()
                        .hover(|style| style.text_color(theme.fg0).bg(theme.bg3))
                        .child("⧉")
                        .tooltip(Tooltip::text(
                            i18n::t!("agent.code_copy_tip"),
                            theme.clone(),
                        ))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |_this, _, _window, cx| {
                                cx.stop_propagation();
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    copy_source.clone(),
                                ));
                            }),
                        );
                    let mut card = div()
                        .relative()
                        .group("code-block")
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .rounded(px(6.))
                        .bg(theme.bg2)
                        .border_1()
                        .border_color(theme.border)
                        .px(px(9.))
                        .py(px(7.))
                        .font_family(ui::code_font(cx))
                        .text_size(px(11.5))
                        .text_color(theme.fg0)
                        .child(self.push_selectable(shown_text, highlights, cx))
                        .child(copy_button);
                    if collapsible {
                        let hidden = total_lines.saturating_sub(CODE_COLLAPSE_HEAD_LINES);
                        let (glyph, label) = if expanded {
                            ("▾", SharedString::from(i18n::t!("agent.code_collapse")))
                        } else {
                            (
                                "▸",
                                SharedString::from(i18n::t!("agent.code_show_more", "n" => hidden)),
                            )
                        };
                        card = card.child(
                            div()
                                .id(("code-fold", entry_index * 256 + block_index))
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .pt(px(1.))
                                .cursor_pointer()
                                .text_size(px(11.))
                                .text_color(theme.fg2)
                                .child(glyph)
                                .child(label)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _window, cx| {
                                        cx.stop_propagation();
                                        this.toggle_code(entry_index, block_index, cx);
                                    }),
                                ),
                        );
                    }
                    card.into_any_element()
                }
                markdown::Block::ListItem {
                    depth,
                    marker,
                    text,
                    spans,
                } => {
                    let bullet: SharedString = match marker {
                        markdown::ListMarker::Bullet => "•".into(),
                        markdown::ListMarker::Ordered(number) => format!("{number}.").into(),
                        markdown::ListMarker::Task(true) => "☑".into(),
                        markdown::ListMarker::Task(false) => "☐".into(),
                    };
                    div()
                        .flex()
                        .gap(px(7.))
                        .pl(px(2.0 + depth as f32 * 16.0))
                        .child(div().flex_none().text_color(theme.fg2).child(bullet))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(self.push_markdown_text(text, &spans, cx)),
                        )
                        .into_any_element()
                }
                markdown::Block::Rule => div()
                    .my(px(2.))
                    .h(px(1.))
                    .bg(theme.border)
                    .into_any_element(),
                // transcript は選択リージョン機構（M13）と結合するため v1 はテキスト表現に留める
                // （パス/URL が ⌘C で取れる方が実用的。インライン画像描画は .md プレビュー側）。
                markdown::Block::Image { source, alt } => {
                    let label: SharedString = if alt.is_empty() {
                        source.into()
                    } else {
                        format!("{alt} — {source}").into()
                    };
                    let link = (
                        0..label.len(),
                        HighlightStyle {
                            color: Some(theme.syntax.function),
                            ..Default::default()
                        },
                    );
                    div()
                        .flex()
                        .gap(px(7.))
                        .child(div().flex_none().text_color(theme.fg2).child("🖼"))
                        .child(div().flex_1().min_w_0().child(self.push_selectable(
                            label,
                            vec![link],
                            cx,
                        )))
                        .into_any_element()
                }
                markdown::Block::Table {
                    alignments,
                    head,
                    rows,
                } => self.render_markdown_table(alignments, head, rows, cx),
            })
            .collect()
    }

    /// GFM 表（transcript 用）。レイアウトは `.md` プレビューの `render_table` と同じ規約
    /// （列幅 = 内容比・罫線 = border・ヘッダ bg2）だが、セル毎に選択リージョンを積むためここに置く。
    fn render_markdown_table(
        &self,
        alignments: Vec<markdown::TableAlign>,
        head: Vec<markdown::TableCell>,
        rows: Vec<Vec<markdown::TableCell>>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = &self.theme;
        let layout = markdown::table_columns(&head, &rows);
        let columns = layout.len();
        // 表示幅 1 単位 → px（ASCII 1 文字 ≒ 本文サイズの 0.75em・折り返し余裕込み）。
        let unit = self.transcript_font_sizes.1 * 0.75;
        let render_row =
            |mut cells: Vec<markdown::TableCell>, header: bool, cx: &mut Context<Self>| {
                cells.resize_with(columns, || markdown::TableCell {
                    text: String::new(),
                    spans: Vec::new(),
                });
                div()
                    .flex()
                    .w_full()
                    .when(header, |row| {
                        row.bg(theme.bg2)
                            .rounded_t(px(5.))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!header, |row| row.border_t_1().border_color(theme.border))
                    .children(cells.into_iter().enumerate().map(|(index, cell)| {
                        let mut element = div()
                            .w(relative(layout[index].fraction))
                            .min_w(px(layout[index].min_units * unit + 14.))
                            .px(px(7.))
                            .py(px(4.))
                            .when(index > 0, |cell| {
                                cell.border_l_1().border_color(theme.border)
                            });
                        element = match alignments.get(index) {
                            Some(markdown::TableAlign::Center) => element.text_center(),
                            Some(markdown::TableAlign::Right) => element.text_right(),
                            _ => element,
                        };
                        element.child(self.push_markdown_text(cell.text, &cell.spans, cx))
                    }))
            };
        div()
            .my(px(2.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .child(render_row(head, true, cx))
            .children(
                rows.into_iter()
                    .map(|cells| render_row(cells, false, cx))
                    .collect::<Vec<_>>(),
            )
            .into_any_element()
    }

    /// markdown インラインスパン → GPUI ハイライト（テーマ色を当てる。リンク/コードは syntax 色）。
    fn md_highlights(&self, spans: &[markdown::Span]) -> Vec<(Range<usize>, HighlightStyle)> {
        let syntax = &self.theme.syntax;
        spans
            .iter()
            .map(|span| {
                let style = match &span.kind {
                    markdown::SpanKind::Strong => HighlightStyle {
                        font_weight: Some(FontWeight::BOLD),
                        ..Default::default()
                    },
                    markdown::SpanKind::Emphasis => HighlightStyle {
                        font_style: Some(gpui::FontStyle::Italic),
                        ..Default::default()
                    },
                    markdown::SpanKind::Strikethrough => HighlightStyle {
                        strikethrough: Some(gpui::StrikethroughStyle {
                            thickness: px(1.),
                            color: Some(self.theme.fg2),
                        }),
                        ..Default::default()
                    },
                    markdown::SpanKind::Code => HighlightStyle {
                        color: Some(syntax.macro_),
                        background_color: Some(self.theme.bg3),
                        ..Default::default()
                    },
                    markdown::SpanKind::Link { .. } => HighlightStyle {
                        color: Some(syntax.function),
                        underline: Some(gpui::UnderlineStyle {
                            thickness: px(1.),
                            color: Some(syntax.function),
                            wavy: false,
                        }),
                        ..Default::default()
                    },
                };
                (span.range.clone(), style)
            })
            .collect()
    }

    /// tree-sitter の意味種別を ACP の現在テーマへ変換する。結果は `(言語, 本文 hash)` でキャッシュ済み。
    fn syntax_highlights(
        &self,
        language: Option<lang::LanguageId>,
        text: &str,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let Some(language) = language else {
            return Vec::new();
        };
        let syntax = &self.theme.syntax;
        self.syntax_cache
            .borrow_mut()
            .highlight(language, text)
            .into_iter()
            .map(|span| {
                let color = match span.kind {
                    lang::HighlightKind::Keyword | lang::HighlightKind::Heading => syntax.keyword,
                    lang::HighlightKind::Function | lang::HighlightKind::Link => syntax.function,
                    lang::HighlightKind::Type | lang::HighlightKind::Strong => syntax.type_,
                    lang::HighlightKind::String | lang::HighlightKind::Code => syntax.string,
                    lang::HighlightKind::Number => syntax.number,
                    lang::HighlightKind::Comment => syntax.comment,
                    lang::HighlightKind::Macro | lang::HighlightKind::Emphasis => syntax.macro_,
                    lang::HighlightKind::Punctuation => syntax.punctuation,
                };
                (
                    span.range,
                    HighlightStyle {
                        color: Some(color),
                        ..Default::default()
                    },
                )
            })
            .collect()
    }

    /// アクティブスレッドが実行中か（Thinking の live 判定に使う）。
    fn active_thread_running(&self) -> bool {
        self.threads
            .get(self.active)
            .is_some_and(|thread| thread.running)
    }

    /// この Thinking エントリがユーザーによって展開されているか（thread.id + entry index キー）。
    fn is_thought_expanded(&self, index: usize) -> bool {
        self.threads
            .get(self.active)
            .is_some_and(|thread| self.expanded_thoughts.contains(&(thread.id.clone(), index)))
    }

    /// Thinking の折り畳み/展開をトグルする（ヘッダクリック）。
    fn toggle_thought(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(id) = self
            .threads
            .get(self.active)
            .map(|thread| thread.id.clone())
        else {
            return;
        };
        let key = (id, index);
        if !self.expanded_thoughts.remove(&key) {
            self.expanded_thoughts.insert(key);
        }
        cx.notify();
    }

    fn is_input_expanded(&self, index: usize) -> bool {
        self.threads
            .get(self.active)
            .is_some_and(|thread| self.expanded_inputs.contains(&(thread.id.clone(), index)))
    }

    /// 長いユーザー入力の折り畳み/展開をトグルする（右上のボタン・畳んだ本文下の文字チップ）。
    fn toggle_input(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(id) = self
            .threads
            .get(self.active)
            .map(|thread| thread.id.clone())
        else {
            return;
        };
        let key = (id, index);
        if !self.expanded_inputs.remove(&key) {
            self.expanded_inputs.insert(key);
        }
        cx.notify();
    }

    /// 畳んだ長い入力の下に出す**文字チップ**（`▸ 全 N 行を表示`・アイコンだけにしない＝押せると分かる）。
    /// 人の発話と necoder の知らせのカードで共用する。
    fn render_input_fold_chip(
        &self,
        index: usize,
        lines: usize,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = &self.theme;
        div()
            .id(("user-fold", index))
            .mt(px(6.))
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(px(11.))
            .font_weight(FontWeight::NORMAL)
            .text_color(theme.fg2)
            .cursor_pointer()
            .hover(|style| style.text_color(theme.fg0))
            .child(div().flex_none().text_size(px(8.)).child("▸"))
            .child(SharedString::from(
                i18n::t!("agent.input_expand", "n" => lines),
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _window, cx| {
                    cx.stop_propagation();
                    this.toggle_input(index, cx);
                }),
            )
            .into_any_element()
    }

    fn is_step_expanded(&self, index: usize) -> bool {
        self.threads
            .get(self.active)
            .is_some_and(|thread| self.expanded_steps.contains(&(thread.id.clone(), index)))
    }

    /// ツール結果（⎿）の折り畳み/展開をトグルする（要約行クリック）。
    fn toggle_step(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(id) = self
            .threads
            .get(self.active)
            .map(|thread| thread.id.clone())
        else {
            return;
        };
        let key = (id, index);
        if !self.expanded_steps.remove(&key) {
            self.expanded_steps.insert(key);
        }
        cx.notify();
    }

    fn is_subagent_expanded(&self, index: usize) -> bool {
        self.threads.get(self.active).is_some_and(|thread| {
            self.expanded_subagents
                .contains(&(thread.id.clone(), index))
        })
    }

    /// サブエージェントの手順（親の Step の下）の折り畳み/展開をトグルする（O17）。
    fn toggle_subagent_steps(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(id) = self
            .threads
            .get(self.active)
            .map(|thread| thread.id.clone())
        else {
            return;
        };
        let key = (id, index);
        if !self.expanded_subagents.remove(&key) {
            self.expanded_subagents.insert(key);
        }
        cx.notify();
    }

    fn is_args_expanded(&self, index: usize) -> bool {
        self.threads
            .get(self.active)
            .is_some_and(|thread| self.expanded_args.contains(&(thread.id.clone(), index)))
    }

    /// ツール引数（⏺ の引数行）の折り畳み/展開をトグルする（引数行クリック）。
    fn toggle_args(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(id) = self
            .threads
            .get(self.active)
            .map(|thread| thread.id.clone())
        else {
            return;
        };
        let key = (id, index);
        if !self.expanded_args.remove(&key) {
            self.expanded_args.insert(key);
        }
        cx.notify();
    }

    fn is_code_expanded(&self, entry_index: usize, block_index: usize) -> bool {
        self.threads.get(self.active).is_some_and(|thread| {
            self.expanded_code
                .contains(&(thread.id.clone(), entry_index, block_index))
        })
    }

    /// AI 応答内コードブロックの折り畳み/展開をトグルする（フッタ行クリック）。
    fn toggle_code(&mut self, entry_index: usize, block_index: usize, cx: &mut Context<Self>) {
        let Some(id) = self
            .threads
            .get(self.active)
            .map(|thread| thread.id.clone())
        else {
            return;
        };
        let key = (id, entry_index, block_index);
        if !self.expanded_code.remove(&key) {
            self.expanded_code.insert(key);
        }
        cx.notify();
    }

    /// Add context のドロップダウン（プロジェクトのファイル候補。クリックで添付）。
    fn render_context_menu(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.clone();
        let accent = self.active_color();
        let attached: Vec<SharedString> = self
            .threads
            .get(self.active)
            .map(|thread| thread.context.clone())
            .unwrap_or_default();
        // fuzzy 絞り込み（全ファイル対象・M12-7）: `@` メンションと同じ並び。
        let matches = file_candidates(&self.context_files, &self.context_query, 15);
        let display: SharedString = if self.context_query.is_empty() {
            SharedString::from(i18n::t!("agent.context_filter"))
        } else {
            SharedString::from(self.context_query.clone())
        };
        let query_color = if self.context_query.is_empty() {
            theme.fg2
        } else {
            theme.fg0
        };
        // キャレットは実際に打てる時（フォーカスがある時）だけ描く（打てないのに打てそうに見せない）。
        let focused = self
            .context_focus
            .as_ref()
            .is_some_and(|focus| focus.is_focused(window));
        let mut menu = div()
            .debug_selector(|| "context-menu".into())
            .absolute()
            .left(px(11.))
            .bottom(px(150.))
            .w(px(320.))
            .max_h(px(300.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(theme.bg2)
            .border_1()
            .border_color(theme.border)
            .rounded(px(8.))
            .p(px(4.))
            // 下の transcript へクリック・ホイールを通さない（候補の上でスクロールしても背面が動かない）。
            .occlude()
            // 入力行（手書きキー流儀・fuzzy は打つたび即時）。
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .mx(px(4.))
                    .mb(px(4.))
                    .h(px(24.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .bg(theme.bg1)
                    .border_1()
                    .border_color(accent)
                    .text_size(px(12.))
                    .text_color(query_color)
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(display),
                    )
                    .when(focused, |row| {
                        row.child(div().flex_none().w(px(1.5)).h(px(13.)).bg(accent))
                    }),
            );
        if let Some(focus) = &self.context_focus {
            menu = menu
                .track_focus(focus)
                .on_key_down(cx.listener(Self::on_context_key_down));
        }
        // 候補が面の高さを超えたら候補の中だけでスクロールする（入力行は上に残す）。
        let rows = div()
            .id("context-files")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        menu.child(
            rows.children(matches.into_iter().enumerate().map(|(file_index, path)| {
                let already = attached.contains(&path);
                div()
                    .id(("context-file", file_index))
                    .debug_selector(move || format!("context-file-{file_index}"))
                    .flex()
                    .items_center()
                    .px(px(9.))
                    .py(px(4.))
                    .rounded(px(5.))
                    .text_size(px(11.5))
                    .text_color(if already { theme.fg2 } else { theme.fg1 })
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.bg3))
                    .child(path.clone())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            // ドロップダウンの track_focus（閉じる面）へフォーカスを渡さない。
                            cx.stop_propagation();
                            this.add_context(path.clone(), cx);
                            this.focus_composer(window, cx);
                        }),
                    )
            })),
        )
    }

    /// ＋context 絞り込みのキー入力（Esc 閉じ / backspace / 印字。Enter は先頭候補を添付）。
    fn on_context_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "escape" => {
                // 親（パネル root）の Esc へ渡さない＝候補を閉じたついでに中断しない。
                cx.stop_propagation();
                self.close_context_menu(window, cx);
            }
            "enter" => {
                // 一覧の先頭（表示と同じ並び）を添付する。以前は並べる前の順で探していて、
                // 見えている先頭と違うファイルが付いた。
                let first = file_candidates(&self.context_files, &self.context_query, 1)
                    .into_iter()
                    .next();
                if let Some(path) = first {
                    self.add_context(path, cx);
                    self.focus_composer(window, cx);
                }
            }
            "backspace" => {
                self.context_query.pop();
                cx.notify();
            }
            _ => {
                let modifiers = event.keystroke.modifiers;
                if modifiers.platform || modifiers.control || modifiers.function {
                    return;
                }
                if let Some(text) = &event.keystroke.key_char {
                    if !text.is_empty() && !text.chars().any(char::is_control) {
                        self.context_query.push_str(text);
                        cx.notify();
                    }
                }
            }
        }
    }

    /// 承認待ちの権限リクエストのカード（composer の直上）。ツール名・編集差分・許可/拒否ボタン。
    /// ターンをブロックしているので、transcript がスクロールしても常に見える位置に置く。
    /// Elicitation（選択肢付き質問）を composer 上部にカードで出す。質問文 + 各フィールドの
    /// 選択肢ボタン + 自由入力欄（Other 欄の付いた質問だけ・O17）+ フッタ（「これで回答」・常に「答えない」）。
    /// 単一選択フィールドが 1 つだけの質問は押した瞬間に確定送信するので「これで回答」を出さない
    /// （自由入力に書いた時だけ出す。書いた文字は押した案に添えて送る）。
    /// 複数選択（トグル）を含む質問は、選び終わりがこちらから判らないので必ず確定ボタンを出す。
    /// 空なら None。
    fn render_elicitation_card(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let thread = self.threads.get(self.active)?;
        let pending = thread.pending_elicitation.as_ref()?;
        let theme = self.theme.clone();
        let color = thread.color;
        let message = pending.message.clone();
        let fields = pending.fields.clone();
        let selections = pending.selections.clone();
        // ラベルが要るのは「フィールドが複数」か「トグルで選ぶフィールドが在る」時。
        let labelled = fields.len() > 1 || fields.iter().any(|field| field.multi);
        // 確定ボタンはそれに加えて、自由入力に書いた時（選ばずに書いた答えは押して送る・O17）。
        let wrote_custom = fields
            .iter()
            .any(|field| !pending.custom_text(&field.name).is_empty());
        let needs_submit = labelled || wrote_custom;
        let all_selected = pending.answers().is_some();

        let mut card = div()
            .id("elicitation-card")
            .mx(px(12.))
            .mb(px(8.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .rounded(px(9.))
            .overflow_hidden()
            .bg(theme.bg2)
            .border_1()
            .border_color(color.alpha(0.6))
            .px(px(11.))
            .py(px(9.))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(theme.fg0)
                    .child(message),
            );

        let mut option_id = 0usize;
        for field in &fields {
            let mut group = div().flex().flex_col().gap(px(4.));
            if labelled {
                group = group.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme.fg2)
                        .child(SharedString::from(field.label.clone())),
                );
            }
            let mut options_row = div().flex().flex_wrap().gap(px(6.));
            for option in &field.options {
                let selected = selections
                    .get(&field.name)
                    .is_some_and(|values| values.contains(&option.value));
                let field_name = field.name.clone();
                let value = option.value.clone();
                option_id += 1;
                options_row = options_row.child(
                    div()
                        .id(("elicit-option", option_id))
                        .px(px(9.))
                        .py(px(4.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(if selected { color } else { theme.border })
                        .bg(if selected { theme.bg3 } else { theme.bg1 })
                        .text_size(px(11.5))
                        .text_color(if selected { theme.fg0 } else { theme.fg1 })
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                        .child(SharedString::from(option.title.clone()))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |panel, _, window, cx| {
                                cx.stop_propagation();
                                let input_had_focus = panel.elicitation_input_focused(window, cx);
                                panel.choose_elicitation_option(
                                    field_name.clone(),
                                    value.clone(),
                                    cx,
                                );
                                panel.refocus_after_elicitation(input_had_focus, window, cx);
                            }),
                        ),
                );
            }
            group = group.child(options_row);
            // 自由入力欄（O17）: 選ぶ代わりに書く・選んだ案に添える（複数選択なら足す）。
            if let Some(input) = pending.custom_inputs.get(&field.name) {
                let blank = pending
                    .custom_texts
                    .get(&field.name)
                    .is_none_or(|text| text.is_empty());
                let written = !pending.custom_text(&field.name).is_empty();
                let placeholder = if field.multi {
                    i18n::t!("agent.elicitation_custom_multi")
                } else {
                    i18n::t!("agent.elicitation_custom_single")
                };
                group = group.child(
                    div()
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(if written { color } else { theme.border })
                        .bg(theme.bg1)
                        .text_size(px(11.5))
                        .child(
                            div()
                                .relative()
                                // 高さを与えないと 1 行ぶんに潰れて文字が出ない（検索欄と同じ）。
                                .h(px(18.))
                                .child(input.clone())
                                .when(blank, |slot| {
                                    slot.child(
                                        div()
                                            .absolute()
                                            .top(px(0.))
                                            .left(px(1.))
                                            .text_color(theme.fg2)
                                            .child(SharedString::from(placeholder)),
                                    )
                                }),
                        ),
                );
            }
            card = card.child(group);
        }

        let mut footer = div().flex().items_center().gap(px(8.));
        if needs_submit {
            footer = footer.child(
                div()
                    .id("elicitation-submit")
                    .px(px(9.))
                    .py(px(3.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(if all_selected { color } else { theme.border })
                    .text_size(px(11.))
                    .text_color(if all_selected { theme.fg0 } else { theme.fg2 })
                    .when(all_selected, |element| {
                        element.cursor_pointer().hover(|style| style.bg(theme.bg3))
                    })
                    .child(SharedString::from(i18n::t!("agent.elicitation_submit")))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|panel, _, window, cx| {
                            cx.stop_propagation();
                            let input_had_focus = panel.elicitation_input_focused(window, cx);
                            panel.submit_elicitation(cx);
                            panel.refocus_after_elicitation(input_had_focus, window, cx);
                        }),
                    ),
            );
        }
        footer = footer.child(
            div()
                .id("elicitation-decline")
                .text_size(px(11.))
                .text_color(theme.fg2)
                .cursor_pointer()
                .hover(|style| style.text_color(theme.fg0))
                .child(SharedString::from(i18n::t!("agent.elicitation_decline")))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|panel, _, window, cx| {
                        cx.stop_propagation();
                        let input_had_focus = panel.elicitation_input_focused(window, cx);
                        panel.decline_elicitation(cx);
                        panel.refocus_after_elicitation(input_had_focus, window, cx);
                    }),
                ),
        );
        card = card.child(footer);
        Some(card.into_any_element())
    }

    /// セッションが切れた印（composer の直上）: 何が起きたかの一文 + 「再開」チップ。送信待ちの
    /// チップと同じ様式（文字チップ・枠 1px・10.5px）。再開中/再開直後の一言（引き継げた・
    /// 引き継げなかった）も同じ場所に薄字で出し、次のターン開始で消す（2026-09-08）。
    fn render_session_banner(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let thread = self.threads.get(self.active)?;
        let theme = self.theme.clone();
        if thread.session_lost {
            // 起動してすぐ終わった時は理由のカード（[`Self::render_exit_card`]）が同じ役をする。
            if thread.startup_exit.is_some() {
                return None;
            }
            let index = self.active;
            let banner = self.session_lost_banner_text();
            return Some(
                div()
                    .id("session-lost")
                    .mx(px(12.))
                    .mb(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(7.))
                    .bg(theme.bg2)
                    .border_1()
                    .border_color(theme.border)
                    .px(px(9.))
                    .py(px(5.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.5))
                            .text_color(theme.fg1)
                            .child(SharedString::from(banner)),
                    )
                    .child(
                        div()
                            .id("session-resume")
                            .flex_none()
                            .px(px(7.))
                            .py(px(2.))
                            .rounded(px(5.))
                            .border_1()
                            .border_color(theme.border)
                            .text_size(px(10.5))
                            .text_color(theme.fg1)
                            .cursor_pointer()
                            .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                            .child(SharedString::from(i18n::t!("agent.session_resume")))
                            .tooltip(Tooltip::text(
                                i18n::t!("agent.session_resume_tip"),
                                theme.clone(),
                            ))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |panel, _, _window, cx| {
                                    cx.stop_propagation();
                                    panel.resume_session(index, cx);
                                }),
                            ),
                    )
                    .into_any_element(),
            );
        }
        let note = thread.session_note.clone()?;
        Some(
            div()
                .mx(px(12.))
                .mb(px(6.))
                .text_size(px(10.5))
                .text_color(theme.fg2)
                .child(note)
                .into_any_element(),
        )
    }

    /// エージェントが追っている目標（`/goal`・O2）を composer の直上に 1 行で常時出す。
    /// Codex / Claude は `SessionInfoUpdate._meta.goal` で目標と状態を送ってくる。面はセッション断
    /// バナーと同じ（bg2・枠・角 7）で、**色は中立**（状態は文字で言う・色相を使わない＝§1.3）。
    /// エージェントが目標への操作を広告していれば（Codex・O17）、状態に合う操作を文字チップで添える:
    /// 進行中 → 一時停止 / 一時停止中 → 再開 / どちらでも → 取り消す。
    fn render_goal(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let thread = self.threads.get(self.active)?;
        let goal = thread.goal.as_ref()?;
        let theme = self.theme.clone();
        let actions = goal_actions_for(goal.status, &thread.goal_actions);
        let status = match goal.status {
            acp_client::GoalStatus::Active => Some(i18n::t!("agent.goal_status_active")),
            acp_client::GoalStatus::Paused => Some(i18n::t!("agent.goal_status_paused")),
            acp_client::GoalStatus::Blocked => Some(i18n::t!("agent.goal_status_blocked")),
            acp_client::GoalStatus::Complete => Some(i18n::t!("agent.goal_status_complete")),
            acp_client::GoalStatus::Limited => Some(i18n::t!("agent.goal_status_limited")),
            acp_client::GoalStatus::Other => None,
        };
        let objective = SharedString::from(goal.objective.clone());
        Some(
            div()
                .id("agent-goal")
                .mx(px(12.))
                .mb(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(7.))
                .bg(theme.bg2)
                .border_1()
                .border_color(theme.border)
                .px(px(9.))
                .py(px(5.))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(10.5))
                        .text_color(theme.fg2)
                        .child(SharedString::from(i18n::t!("agent.goal_label"))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(theme.fg1)
                        .child(objective.clone()),
                )
                .children(status.map(|status| {
                    div()
                        .flex_none()
                        .text_size(px(10.5))
                        .text_color(theme.fg2)
                        .child(SharedString::from(status))
                }))
                .children(actions.into_iter().map(|action| {
                    let label = match action {
                        acp_client::GoalAction::Pause => i18n::t!("agent.goal_pause"),
                        acp_client::GoalAction::Resume => i18n::t!("agent.goal_resume"),
                        acp_client::GoalAction::Clear => i18n::t!("agent.goal_clear"),
                    };
                    let id = match action {
                        acp_client::GoalAction::Pause => "goal-pause",
                        acp_client::GoalAction::Resume => "goal-resume",
                        acp_client::GoalAction::Clear => "goal-clear",
                    };
                    div()
                        .id(id)
                        .flex_none()
                        .px(px(7.))
                        .py(px(2.))
                        .rounded(px(5.))
                        .border_1()
                        .border_color(theme.border)
                        .text_size(px(10.5))
                        .text_color(theme.fg1)
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                        .child(SharedString::from(label))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |panel, _, _window, cx| {
                                cx.stop_propagation();
                                panel.send_goal_action(action, cx);
                            }),
                        )
                }))
                .tooltip(Tooltip::text(objective, theme.clone()))
                .into_any_element(),
        )
    }

    /// 目標への操作を送る（アクティブスレッド・O17）。結果はエージェントが送り直す目標の状態で映る。
    fn send_goal_action(&mut self, action: acp_client::GoalAction, cx: &mut Context<Self>) {
        let Some(thread) = self.threads.get(self.active) else {
            return;
        };
        if let Some(command_tx) = thread.command_tx.as_ref() {
            command_tx.unbounded_send(SessionCommand::Goal(action)).ok();
        }
        cx.notify();
    }

    /// 送信待ち（UI-SPEC §6）。応答を待っている差し込みを先頭に `差し込み中…` で出し、続けて送信待ちの
    /// 行。行の「今すぐ」は差し込める相手なら `今すぐ差し込む`、それ以外（と slash コマンド）は
    /// `中断して今すぐ`。差し込みを待っている間は押せない（1 本ずつ）。
    fn render_queued_prompts(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let thread = self.threads.get(self.active)?;
        let steering = thread.steering.as_ref().map(|steer| steer.prompt.clone());
        if thread.queued_prompts.is_empty() && steering.is_none() {
            return None;
        }
        let theme = self.theme.clone();
        let color = thread.color;
        let steerable = thread.steerable;
        let prompts = thread.queued_prompts.clone();
        let count = prompts.len() + usize::from(steering.is_some());
        let row = |preview: &str| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(7.))
                .bg(theme.bg2)
                .border_1()
                .border_color(color.alpha(0.4))
                .px(px(9.))
                .py(px(5.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(px(11.5))
                        .text_color(theme.fg1)
                        .child(step_args_preview("", preview)),
                )
        };
        let mut card = div()
            .id("queued-prompts")
            .mx(px(12.))
            .mb(px(8.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .text_size(px(10.))
                    .text_color(theme.fg2)
                    .child(SharedString::from(
                        i18n::t!("agent.queued_title", "n" => count),
                    )),
            );
        if let Some(prompt) = &steering {
            card = card.child(
                row(prompt).child(
                    div()
                        .flex_none()
                        .px(px(7.))
                        .py(px(2.))
                        .text_size(px(10.5))
                        .text_color(theme.fg2)
                        .child(SharedString::from(i18n::t!("agent.queue_steering"))),
                ),
            );
        }
        for (index, prompt) in prompts.iter().enumerate() {
            let label = if steerable && !is_slash_command(prompt) {
                i18n::t!("agent.queue_steer_now")
            } else {
                i18n::t!("agent.queue_send_now")
            };
            let send_now = div()
                .id(("queue-send-now", index))
                .flex_none()
                .px(px(7.))
                .py(px(2.))
                .rounded(px(5.))
                .border_1()
                .border_color(theme.border)
                .text_size(px(10.5))
                .child(SharedString::from(label));
            // 差し込みの応答を待っている間は押せない（1 本ずつ・押しても `send_queued_now` が無視する）。
            let send_now = if steering.is_some() {
                send_now.text_color(theme.fg2)
            } else {
                send_now
                    .text_color(theme.fg1)
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |panel, _, _window, cx| {
                            cx.stop_propagation();
                            panel.send_queued_now(index, cx);
                        }),
                    )
            };
            card = card.child(
                row(prompt).child(send_now).child(
                    div()
                        .id(("queue-remove", index))
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(theme.fg2)
                        .cursor_pointer()
                        .hover(|style| style.text_color(theme.fg0))
                        .child("✕")
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |panel, _, _window, cx| {
                                cx.stop_propagation();
                                panel.remove_queued_prompt(index, cx);
                            }),
                        ),
                ),
            );
        }
        Some(card.into_any_element())
    }

    /// 「再ログインが必要」カード（composer の直上・承認カードと同じ流儀）。認証切れは一般のエラーと
    /// 違い**ユーザーがターミナルで 1 行打てば直る**ので、打つべきコマンドと再接続導線をここに置く。
    /// 再接続は直近の指示を同じセッションへ送り直す（会話履歴も、adapter 側の文脈も捨てない）。
    /// 起動してすぐ終わったエージェントのカード（composer の上）: 見出し「起動してすぐ終了しました」+
    /// エージェント名、終わり方と「画面だけ・保存しません」の一文、stderr の末尾（等幅・高さの上限の中で
    /// スクロール）、「再開」「閉じる」。stderr は保存も記録もしない（[`Thread::startup_exit`]）。
    fn render_exit_card(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let thread = self.threads.get(self.active)?;
        let exited = thread.startup_exit.as_ref()?;
        let theme = self.theme.clone();
        let index = self.active;
        let stderr = if exited.stderr.is_empty() {
            i18n::t!("agent.exit_no_stderr")
        } else {
            exited.stderr.join("\n")
        };
        let button = |id: &'static str, label: String| {
            div()
                .id(id)
                .flex_none()
                .px(px(7.))
                .py(px(2.))
                .rounded(px(5.))
                .border_1()
                .border_color(theme.border)
                .text_size(px(10.5))
                .text_color(theme.fg1)
                .cursor_pointer()
                .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                .child(SharedString::from(label))
        };
        Some(
            div()
                .id("exit-card")
                .mx(px(12.))
                .mb(px(8.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .rounded(px(9.))
                .bg(theme.bg2)
                .border_1()
                .border_color(theme.border)
                .px(px(11.))
                .py(px(9.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg0)
                                .child(SharedString::from(i18n::t!("agent.exit_title"))),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(11.5))
                                .text_color(theme.fg1)
                                .child(thread.agent.clone()),
                        )
                        .child(
                            button("exit-card-resume", i18n::t!("agent.session_resume"))
                                .tooltip(Tooltip::text(
                                    i18n::t!("agent.session_resume_tip"),
                                    theme.clone(),
                                ))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |panel, _, _window, cx| {
                                        cx.stop_propagation();
                                        panel.resume_session(index, cx);
                                    }),
                                ),
                        )
                        .child(
                            button("exit-card-dismiss", i18n::t!("agent.exit_dismiss"))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |panel, _, _window, cx| {
                                        cx.stop_propagation();
                                        panel.dismiss_exit_card(index, cx);
                                    }),
                                ),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.fg1)
                        .child(SharedString::from(i18n::t!(
                            "agent.exit_body",
                            "status" => exit_status_text(exited)
                        ))),
                )
                .child(
                    div()
                        .id("exit-card-stderr")
                        .max_h(px(160.))
                        .overflow_y_scroll()
                        .rounded(px(6.))
                        .bg(theme.bg1)
                        .border_1()
                        .border_color(theme.border)
                        .px(px(8.))
                        .py(px(6.))
                        .font_family(ui::code_font(cx))
                        .text_size(px(11.))
                        .text_color(theme.fg0)
                        .child(SharedString::from(stderr)),
                )
                .into_any_element(),
        )
    }

    /// 起動してすぐ終わった時のカードを閉じる（理由を読んだ後）。セッションが切れた印は残るので、
    /// 代わりにいつもの「切れました」のバナーが出る。
    fn dismiss_exit_card(&mut self, thread_index: usize, cx: &mut Context<Self>) {
        if let Some(thread) = self.threads.get_mut(thread_index) {
            thread.startup_exit = None;
        }
        cx.notify();
    }

    fn render_auth_card(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let thread = self.threads.get(self.active)?;
        if !thread.auth_required {
            return None;
        }
        let theme = self.theme.clone();
        let color = thread.color;
        // 方式の広告があれば方式のボタン（ACP の authenticate）。無ければ従来のコマンドの案内。
        let choices = thread.auth_choices.clone();
        let login = thread.auth_login.clone();
        let detail = thread.auth_detail.clone();
        let login_command = acp_client::AgentKind::by_label(&thread.agent)
            .and_then(|kind| kind.login_command())
            .filter(|_| choices.is_empty());
        let body = match (&login, choices.is_empty(), login_command) {
            (Some(login), _, _) => {
                i18n::t!("agent.auth_login_running", "method" => &login.method)
            }
            (None, false, _) => i18n::t!("agent.auth_login_choose", "agent" => thread.agent),
            (None, true, Some(_)) => i18n::t!("agent.auth_required_body"),
            (None, true, None) => {
                i18n::t!("agent.auth_required_body_generic", "agent" => thread.agent)
            }
        };
        let title = if choices.is_empty() {
            i18n::t!("agent.auth_required_title")
        } else {
            i18n::t!("agent.auth_login_title")
        };
        let has_last_prompt = thread
            .entries
            .iter()
            .any(|entry| matches!(entry, Entry::User(_)));
        let reconnect_label = if has_last_prompt {
            i18n::t!("agent.auth_reconnect_resend")
        } else {
            i18n::t!("agent.auth_reconnect")
        };
        let button = |id: gpui::ElementId, label: String| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .px(px(11.))
                .py(px(3.))
                .rounded(px(6.))
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .child(SharedString::from(label))
        };
        let quiet_button = |id: gpui::ElementId, label: String| {
            button(id, label)
                .border_1()
                .border_color(theme.border)
                .text_color(theme.fg1)
                .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
        };
        let dismiss_label = if login.is_some() {
            i18n::t!("agent.auth_login_cancel")
        } else {
            i18n::t!("agent.auth_dismiss")
        };
        let login_url = login.as_ref().and_then(|login| login.url.clone());
        let show_reconnect = login.is_none();
        let reconnect = if choices.is_empty() {
            button("auth-reconnect".into(), reconnect_label)
                .bg(color)
                .text_color(theme.bg0)
                .hover(|style| style.opacity(0.85))
        } else {
            quiet_button("auth-reconnect".into(), reconnect_label)
        };
        let card = div()
            .id("auth-card")
            .mx(px(12.))
            .mb(px(8.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .rounded(px(9.))
            .overflow_hidden()
            .bg(theme.bg2)
            .border_1()
            .border_color(color.alpha(0.6))
            .px(px(11.))
            .py(px(9.))
            // ヘッダ: 「再ログインが必要」+ エージェント名
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(7.))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color)
                            .child(SharedString::from(title)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.5))
                            .text_color(theme.fg0)
                            .child(thread.agent.clone()),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.fg1)
                    .child(SharedString::from(body)),
            )
            // 前のログインが通らなかった理由（エージェントの言葉のまま）。
            .when_some(detail, |card, detail| {
                card.child(
                    div()
                        .id("auth-detail")
                        .text_size(px(11.5))
                        .text_color(theme.fg0)
                        .child(SharedString::from(detail)),
                )
            })
            // 打つべきコマンド（等幅・承認カードの rawInput と同じ箱）
            .when_some(login_command, |card, command| {
                card.child(
                    div()
                        .id("auth-login-command")
                        .rounded(px(6.))
                        .bg(theme.bg1)
                        .border_1()
                        .border_color(theme.border)
                        .px(px(8.))
                        .py(px(6.))
                        .font_family(ui::code_font(cx))
                        .text_size(px(11.))
                        .text_color(theme.fg0)
                        .child(SharedString::from(command)),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    // 方式はどれも同じ重さで並べる（エージェントの並び順のまま・necoder は勧めない）。
                    .when(login.is_none(), |row| {
                        row.children(choices.iter().enumerate().map(|(index, choice)| {
                            let choice = choice.clone();
                            quiet_button(("auth-method", index).into(), choice.name.clone())
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _window, cx| {
                                        this.start_auth_login(choice.clone(), cx)
                                    }),
                                )
                        }))
                    })
                    .when_some(login_url, |row, url| {
                        row.child(
                            quiet_button(
                                "auth-open-browser".into(),
                                i18n::t!("agent.auth_login_open_browser"),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |_this, _, _window, cx| cx.open_url(&url)),
                            ),
                        )
                    })
                    .when(show_reconnect, |row| {
                        row.child(reconnect.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _window, cx| this.reconnect_after_auth(cx)),
                        ))
                    })
                    .child(
                        quiet_button("auth-dismiss".into(), dismiss_label).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _window, cx| this.dismiss_auth_card(cx)),
                        ),
                    ),
            );
        Some(card.into_any_element())
    }

    fn render_permission_card(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let thread = self.threads.get(self.active)?;
        let pending = thread.pending_permission.as_ref()?;
        let theme = self.theme.clone();
        let color = thread.color;

        // 「エディタで開く」（M12-6）: 各 diff を unified で transient タブへ（compact 表示は要約に格下げ）。
        let diff_payloads: Vec<(String, String, String)> = pending
            .diffs
            .iter()
            .map(|diff| {
                let name = std::path::Path::new(&diff.path)
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| diff.path.clone());
                (
                    name,
                    diff.old_text.clone().unwrap_or_default(),
                    diff.new_text.clone(),
                )
            })
            .collect();
        let mut card = div()
            .id("permission-card")
            .mx(px(12.))
            .mb(px(8.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .rounded(px(9.))
            .overflow_hidden()
            .bg(theme.bg2)
            .border_1()
            .border_color(color.alpha(0.6))
            .px(px(11.))
            .py(px(9.))
            .when(!diff_payloads.is_empty(), |card| {
                card.child(
                    div()
                        .id("permission-open-diff")
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .px(px(7.))
                        .py(px(3.))
                        .rounded(px(5.))
                        .border_1()
                        .border_color(theme.border)
                        .text_size(px(10.5))
                        .text_color(theme.fg1)
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                        .child(SharedString::from(i18n::t!("agent.open_diff_tab")))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |_panel, _, _window, cx| {
                                for (name, old_text, new_text) in diff_payloads.clone() {
                                    cx.emit(PanelEvent::OpenDiffRequest {
                                        title: name,
                                        old_text,
                                        new_text,
                                    });
                                }
                            }),
                        ),
                )
            })
            // ヘッダ: 「承認が必要」+ ツールタイトル
            // 折返す側（タイトル）は `flex_1` + `min_w_0` のセット（モジュール冒頭「伸縮テキストの作法」）。
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(7.))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color)
                            .child(SharedString::from(i18n::t!("agent.permission_needed"))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.5))
                            .text_color(theme.fg0)
                            .child(connector_card_title(&pending.title)),
                    ),
            );

        // Diff の無いツール（Bash/Fetch/MCP）は実引数（rawInput）を逐語表示する。これが無いと
        // agent 任せの title だけで承認＝tool poisoning を検知できない（ACP #1979 / GHSA-f2g4）。
        // 行ごとに child 化して改行を確実に反映（長い行はカード幅で折り返す）。
        if let Some(raw_input) = &pending.raw_input {
            let mut block = div()
                .id("permission-raw-input")
                .flex()
                .flex_col()
                .max_h(px(168.))
                .overflow_hidden()
                .rounded(px(6.))
                .bg(theme.bg1)
                .border_1()
                .border_color(theme.border)
                .px(px(8.))
                .py(px(6.))
                .font_family(ui::code_font(cx))
                .text_size(px(11.))
                .text_color(theme.fg1);
            for line in raw_input.lines() {
                block = block.child(SharedString::from(line.to_string()));
            }
            card = card.child(block);
        }

        // 編集差分（あれば）を diff レビューとして表示。
        for diff in &pending.diffs {
            card = card.child(render_diff(diff, &theme, ui::code_font(cx)));
        }

        // 許可/拒否ボタン列（選択肢は ACP が広告したもの。添字で応答）。
        let buttons = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .children(
                pending
                    .options
                    .iter()
                    .enumerate()
                    .filter(|(_, option)| {
                        // コネクタの「常に許可」は設定へ覚えるので、Chat でも出す。
                        !(self.chat_mode
                            && option.kind == PermissionKind::AllowAlways
                            && pending.chat_grantable.is_empty()
                            && settings_core::parse_connector_tool(&pending.title).is_none())
                    })
                    .map(|(index, option)| permission_button(index, option, color, &theme, cx)),
            );
        card = card.child(buttons);

        Some(card.into_any_element())
    }

    /// composer 高さのドラッグ中に呼ばれる（root の on_mouse_move）。上へ動かすと高くなる。
    fn on_composer_resize_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.resizing_composer {
            return;
        }
        // 左ボタンを離した状態で来た move（枠外 up 等）は終了扱いにする。
        if event.pressed_button != Some(MouseButton::Left) {
            self.resizing_composer = false;
            cx.notify();
            return;
        }
        let dy = f32::from(event.position.y) - self.composer_resize_start_y;
        // 上縁ハンドルを上へ（dy 負）動かすと高くなる。
        self.composer_height =
            (self.composer_resize_start_height - dy).clamp(COMPOSER_INPUT_MIN, COMPOSER_INPUT_MAX);
        cx.notify();
    }

    /// composer 高さのドラッグ終了（root の on_mouse_up）。
    fn on_composer_resize_end(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.resizing_composer {
            self.resizing_composer = false;
            cx.notify();
        }
    }

    /// 親の Agent dock 幅が変わった時、composer の EditorElement を再レイアウトする。
    /// EditorView は prepaint の実 bounds から折返し桁数を計算するため、幅変更時に明示的に
    /// notify すれば、以前の dock 幅で作った wrap map をそのまま使い続けない。
    pub fn parent_width_changed(&mut self, cx: &mut Context<Self>) {
        self.composer.update(cx, |_composer, cx| cx.notify());
        cx.notify();
    }

    /// composer の `/` 補完（O2）。composer の真上に重ねる。面は ＋context・選択ピルのメニューと
    /// 同じ（bg2・枠 1px・角 8・影）で、**色は中立**（選択中の行は bg3・識別色は使わない＝§1.3）。
    /// コマンド名を打っている間は候補（名前・引数ヒント・説明）を、`/name ` まで入って引数がまだ
    /// 空の間はそのコマンドの引数ヒントだけを 1 行出す。
    fn render_slash_popup(
        &self,
        composer_focused: bool,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if !composer_focused || self.slash.input == SlashInput::Inactive {
            return None;
        }
        let theme = self.theme.clone();
        let commands = self.slash_commands();
        let display_name = |name: &str| -> SharedString {
            if name.starts_with('$') {
                SharedString::from(name.to_string())
            } else {
                SharedString::from(format!("/{name}"))
            }
        };
        let card = || {
            div()
                .flex()
                .flex_col()
                .w_full()
                .bg(theme.bg2)
                .border_1()
                .border_color(theme.border)
                .rounded(px(8.))
                .p(px(4.))
                .shadow(vec![gpui::BoxShadow::new(
                    px(0.),
                    px(6.),
                    gpui::hsla(0., 0., 0., 0.4),
                )
                .blur_radius(px(16.))])
                // 下の transcript へクリック・ホイールを通さない。
                .occlude()
        };
        let body = match &self.slash.input {
            SlashInput::Query(_) => {
                let items = self.slash_popup_items();
                if items.is_empty() {
                    return None;
                }
                let selected = self.slash.selected.min(items.len() - 1);
                // 選んでいる行が必ず見えるように、最大行数の窓をずらす。
                let start = selected.saturating_sub(SLASH_POPUP_ROWS - 1);
                let rows = items
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(SLASH_POPUP_ROWS)
                    .filter_map(|(position, &command_index)| {
                        let command = commands.get(command_index)?;
                        let is_selected = position == selected;
                        Some(
                            div()
                                .id(("slash-command", position))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .px(px(9.))
                                .py(px(4.))
                                .rounded(px(5.))
                                .cursor_pointer()
                                .when(is_selected, |row| row.bg(theme.bg3))
                                .hover(|style| style.bg(theme.bg3))
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(px(12.))
                                        .text_color(if is_selected { theme.fg0 } else { theme.fg1 })
                                        .child(display_name(&command.name)),
                                )
                                // 引数ヒントは斜体で説明と見分ける（どちらも fg2・色は足さない）。
                                .children(command.hint.clone().map(|hint| {
                                    div()
                                        .flex_none()
                                        .max_w(px(200.))
                                        .truncate()
                                        .italic()
                                        .text_size(px(11.))
                                        .text_color(theme.fg2)
                                        .child(hint)
                                }))
                                // 説明は残りの幅で 1 行に切る（flex 行で縮ませる本文は flex_1 + min_w_0）。
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.))
                                        .text_color(theme.fg2)
                                        .child(command.description.clone()),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _window, cx| {
                                        this.accept_slash_command(command_index, cx);
                                        cx.notify();
                                    }),
                                ),
                        )
                    })
                    .collect::<Vec<_>>();
                card().children(rows).child(
                    div()
                        .mt(px(2.))
                        .px(px(9.))
                        .pt(px(4.))
                        .pb(px(2.))
                        .border_t_1()
                        .border_color(theme.border)
                        .text_size(px(10.))
                        .text_color(theme.fg2)
                        .child(SharedString::from(i18n::t!(
                            "agent.slash_footer",
                            "count" => items.len()
                        ))),
                )
            }
            SlashInput::AwaitingArgs(name) => {
                let hint = commands
                    .iter()
                    .find(|command| command.name == *name)
                    .and_then(|command| command.hint.clone())?;
                card().child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(9.))
                        .py(px(4.))
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(12.))
                                .text_color(theme.fg1)
                                .child(display_name(name)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .italic()
                                .text_size(px(11.))
                                .text_color(theme.fg2)
                                .child(hint),
                        ),
                )
            }
            SlashInput::Inactive => return None,
        };
        Some(
            div()
                .absolute()
                .left(px(12.))
                .right(px(12.))
                // composer の上端に付ける（composer は自動で伸びるので px で決めない）。4px 浮かせる。
                .bottom(relative(1.))
                .pb(px(4.))
                .child(body)
                .into_any_element(),
        )
    }

    /// composer の `@` 補完（2026-09-30）。`/` 補完と同じ面・同じ置き場所（composer の真上）で、
    /// **色は中立**（選択中の行は bg3）。行 = ファイル名 + 置き場所のフォルダ（fg2）。候補は ＋context と
    /// 同じ一覧・同じ並び。フォーカスは入力欄のまま（打ち続けられる・IME もそのまま）。
    fn render_mention_popup(
        &self,
        composer_focused: bool,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if !composer_focused || !self.mention.open() {
            return None;
        }
        let theme = self.theme.clone();
        let selected = self
            .mention
            .selected
            .min(self.mention.candidates.len().saturating_sub(1));
        let rows = self
            .mention
            .candidates
            .iter()
            .enumerate()
            .map(|(index, path)| {
                let (name, directory) = split_file_label(path);
                let is_selected = index == selected;
                div()
                    .id(("mention-file", index))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(9.))
                    .py(px(4.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .when(is_selected, |row| row.bg(theme.bg3))
                    .hover(|style| style.bg(theme.bg3))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(if is_selected { theme.fg0 } else { theme.fg1 })
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(theme.fg2)
                            .child(directory),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _window, cx| {
                            this.accept_mention(index, cx);
                            cx.notify();
                        }),
                    )
            })
            .collect::<Vec<_>>();
        Some(
            div()
                .absolute()
                .left(px(12.))
                .right(px(12.))
                // `/` 補完と同じく composer の上端に付ける（composer は自動で伸びるので px で決めない）。
                .bottom(relative(1.))
                .pb(px(4.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .bg(theme.bg2)
                        .border_1()
                        .border_color(theme.border)
                        .rounded(px(8.))
                        .p(px(4.))
                        .shadow(vec![gpui::BoxShadow::new(
                            px(0.),
                            px(6.),
                            gpui::hsla(0., 0., 0., 0.4),
                        )
                        .blur_radius(px(16.))])
                        // 下の transcript へクリック・ホイールを通さない。
                        .occlude()
                        .children(rows)
                        .child(
                            div()
                                .mt(px(2.))
                                .px(px(9.))
                                .pt(px(4.))
                                .pb(px(2.))
                                .border_t_1()
                                .border_color(theme.border)
                                .text_size(px(10.))
                                .text_color(theme.fg2)
                                .child(SharedString::from(i18n::t!("agent.mention_footer"))),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_composer(&self, composer_focused: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.clone();
        // 「書き込み: フォルダ + 添付」は、エージェントが聞いてくる既定のモードの時だけ本当のこと。
        let chat_scope_applies = self.chat_mode
            && self.threads.get(self.active).is_some_and(|thread| {
                thread.permission_mode.as_ref() == chat_core::preset::PERMISSION_MODE
            });
        let color = self.active_color();
        // 本文が `!` の間は「シェルへ行く」見た目（枠・宛先・実行ボタンを syn-mac に・#37）。
        let shell_mode = self.shell_input;
        let shell_color = theme.syntax.macro_;
        let drop_glow = color.alpha(0.14); // ファイル D&D 中のハイライト
        let activity = self
            .threads
            .get(self.active)
            .map(|thread| thread.activity())
            .unwrap_or(ThreadActivity::Idle);
        let thread_name = self
            .threads
            .get(self.active)
            .map(|thread| thread.name.clone())
            .unwrap_or_default();
        let destination = match &self.dest_branch {
            Some(branch) => format!("{} ⎇ {branch}", self.dest_project),
            None => self.dest_project.to_string(),
        };
        let context: Vec<SharedString> = self
            .threads
            .get(self.active)
            .map(|thread| thread.context.clone())
            .unwrap_or_default();
        // 稼働中ラインの素材（実行中のみ描く）。digest は P1 の live 合成をそのまま使う。
        let running = matches!(activity, ThreadActivity::Working);
        let active_thread = self.threads.get(self.active);
        let running_elapsed = active_thread
            .and_then(|thread| thread.turn_started_at)
            .map(|started| started.elapsed().as_secs());
        let running_tokens = active_thread.map(|thread| thread.tokens_used).unwrap_or(0);
        let running_digest = active_thread.and_then(|thread| thread.live_digest());

        div()
            .id("composer-drop")
            .relative() // `/` 補完を composer の真上へ重ねる基準
            .flex_none()
            .w_full()
            .min_w_0()
            .px(px(12.))
            .py(px(10.))
            .bg(theme.bg1)
            .border_t_1()
            .border_color(theme.border)
            // ファイル D&D → @メンション参照。Finder（ExternalPaths）とエクスプローラ（DraggedFile）両対応。
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(drop_glow))
            .drag_over::<DraggedFile>(move |style, _, _, _| style.bg(drop_glow))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
                for path in paths.paths() {
                    this.add_context_path(path, cx);
                }
            }))
            .on_drop(cx.listener(|this, dragged: &DraggedFile, _window, cx| {
                this.add_context(dragged.path.clone(), cx);
            }))
            .children(self.render_slash_popup(composer_focused, cx))
            .children(self.render_mention_popup(composer_focused, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .min_w_0()
                    .rounded(px(9.))
                    .bg(theme.bg0)
                    .border_1()
                    .border_color(if shell_mode {
                        shell_color
                    } else {
                        color.alpha(0.5)
                    })
                    .px(px(11.))
                    .py(px(8.))
                    // 上縁リサイズハンドル: 掴んで上下ドラッグで入力欄の高さを変える（固定 68px の解消）。
                    .child(
                        div()
                            .id("composer-resize")
                            .w_full()
                            .h(px(7.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor(CursorStyle::ResizeUpDown)
                            .child(
                                div()
                                    .w(px(26.))
                                    .h(px(2.))
                                    .rounded_full()
                                    .bg(theme.fg2.alpha(0.45)),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                                    this.resizing_composer = true;
                                    this.composer_resize_start_y = f32::from(event.position.y);
                                    this.composer_resize_start_height = this.composer_height;
                                    cx.notify();
                                }),
                            ),
                    )
                    // 宛先チップ: どのスレッド/PJ・ブランチに送るかを常に明示（混戦対策）
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .pb(px(6.))
                            .text_size(px(10.5))
                            .text_color(theme.fg1)
                            .child(activity_dot("dest-dot", 8.0, color, activity))
                            .child(thread_name)
                            .child(div().flex_1())
                            .when(!shell_mode, |row| {
                                row.child(div().text_color(theme.fg2).child(destination))
                            })
                            // シェルモード: どこで走るかを出す（リモートへの誤爆防止）。
                            .when(shell_mode, |row| {
                                row.child(self.render_shell_badge()).children(
                                    self.shell_place().map(|place| {
                                        div()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .font_family(ui::code_font(cx))
                                            .text_color(theme.fg2)
                                            .child(SharedString::from(format!("$ {place}")))
                                    }),
                                )
                            }),
                    )
                    // Add context: ＋ ボタン + 添付チップ（× で外す）
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(5.))
                            .pb(px(6.))
                            .child(
                                div()
                                    .id("add-context")
                                    .flex()
                                    .items_center()
                                    .px(px(7.))
                                    .py(px(2.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(theme.border)
                                    .text_size(px(10.5))
                                    .text_color(theme.fg2)
                                    .cursor_pointer()
                                    .hover(|style| {
                                        style.text_color(theme.fg0).border_color(theme.fg1)
                                    })
                                    .child("＋ context")
                                    .tooltip(Tooltip::text(
                                        i18n::t!("agent.attach_tip"),
                                        theme.clone(),
                                    ))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            // 祖先（Workspace root）の track_focus にフォーカスを
                                            // 奪い返させない（開いた直後の絞り込み欄が死ぬ・#39）。
                                            cx.stop_propagation();
                                            this.toggle_context_menu(window, cx)
                                        }),
                                    ),
                            )
                            .children(context.into_iter().enumerate().map(|(index, path)| {
                                let label = self
                                    .context_labels
                                    .get(&path)
                                    .cloned()
                                    .unwrap_or_else(|| context_chip_label(&path));
                                // チップは**短く読める名前**にして、全体はツールチップで見せる
                                // （貼り付けた画像のキャッシュのパスをそのまま出すと長い上に読めない）。
                                let theme_for_tip = theme.clone();
                                div()
                                    .id(("context-chip", index))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .px(px(7.))
                                    .py(px(2.))
                                    .rounded(px(6.))
                                    .bg(theme.bg3)
                                    .text_size(px(10.5))
                                    .text_color(theme.fg1)
                                    .child(label)
                                    // 送信後もチップが残る＝次の送信にも付く、をここで言う（2026-09-30
                                    // 「毎回送ってる？ 実は送れてない？」と本人が迷った）。
                                    .tooltip(Tooltip::text(
                                        i18n::t!("agent.attach_chip_tip", "path" => path),
                                        theme_for_tip,
                                    ))
                                    .child(
                                        div()
                                            .id(("context-chip-x", index))
                                            .text_color(theme.fg2)
                                            .cursor_pointer()
                                            .hover(|style| style.text_color(theme.fg0))
                                            .child("×")
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, _window, cx| {
                                                    this.remove_context(index, cx)
                                                }),
                                            ),
                                    )
                            }))
                            // `!` の結果のうち、次の送信に添える予定の物（#37）。
                            .children(self.render_shell_chips(cx)),
                    )
                    // composer 本体（平坦 EditorView。Enter=改行 / ⌘Enter=送信 / IME 確定 Enter は送信にしない）
                    // 高さは内容に合わせて自動で伸びる（auto-grow）: 基準高 composer_height
                    // （上縁ハンドルで可変＝最低高として効く）〜 COMPOSER_INPUT_MAX。
                    // 上限を超えた長文は EditorView の内部スクロール + キャレット追従に任せる。
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .h(px({
                                let content_height =
                                    f32::from(self.composer.read(cx).content_height());
                                // 埋め込み（Fleet の作業ペイン）は上下分割で背が低くなりうる。
                                // 空の入力欄が 86px を占めると composer ごと下へはみ出して
                                // 切れるので、基準高を最小まで下げる（打てば auto-grow で伸びる）。
                                let base = if self.embedded {
                                    self.composer_height.min(COMPOSER_INPUT_MIN)
                                } else {
                                    self.composer_height
                                };
                                (content_height + COMPOSER_INPUT_GROW_SLACK)
                                    .clamp(base, COMPOSER_INPUT_MAX)
                            }))
                            .overflow_hidden()
                            // `/` 補完が開いている間だけ ↑↓ / Enter・Tab / Esc を先取りする（O2）。
                            // composer の Editor アクションより先に capture で受け、閉じている時・
                            // IME 変換中は何もせず composer へ流す。
                            .capture_action(cx.listener(|this, _: &editor_view::MoveUp, _, cx| {
                                this.on_completion_key(CompletionKey::Up, cx)
                            }))
                            .capture_action(cx.listener(
                                |this, _: &editor_view::MoveDown, _, cx| {
                                    this.on_completion_key(CompletionKey::Down, cx)
                                },
                            ))
                            .capture_action(cx.listener(|this, _: &editor_view::Newline, _, cx| {
                                this.on_completion_key(CompletionKey::Accept, cx)
                            }))
                            .capture_action(cx.listener(
                                |this, _: &editor_view::TabIndent, _, cx| {
                                    this.on_completion_key(CompletionKey::Accept, cx)
                                },
                            ))
                            .capture_action(cx.listener(|this, _: &editor_view::Cancel, _, cx| {
                                this.on_completion_key(CompletionKey::Dismiss, cx)
                            }))
                            .child(self.composer.clone()),
                    )
                    // 本文が `!` で始まる間: シェルで走ること（走らせられない理由）を 1 行（#37）。
                    .children(self.render_shell_hint(cx))
                    // Zed 風の下部コントロール列: エージェント / 権限モード / モデル / effort
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.))
                            .pt(px(6.))
                            .child(self.render_selector_pill(Selector::Agent, cx))
                            .child(self.render_selector_pill(Selector::Mode, cx))
                            // 既定のモードの間は、書ける範囲を示す
                            // （フォルダの中は自動で許可・渡したファイルは初回だけ確認・それ以外は拒否）。
                            .when(chat_scope_applies, |row| {
                                row.child(
                                    div()
                                        .id("chat-write-scope")
                                        .px(px(6.))
                                        .text_size(px(10.5))
                                        .text_color(theme.fg2)
                                        .child(SharedString::from(i18n::t!("chat.write_scope")))
                                        .tooltip(ui::Tooltip::text(
                                            SharedString::from(i18n::t!("chat.write_scope_tip")),
                                            theme.clone(),
                                        )),
                                )
                            })
                            .child(self.render_selector_pill(Selector::Model, cx))
                            .child(self.render_selector_pill(Selector::Effort, cx)),
                    )
                    // 送信行: [Enter 挙動トグル] … [送信ボタン（現ヒント付き）]
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .pt(px(6.))
                            // Enter の挙動トグル（日本語 IME の誤送信対策。設定に永続化）。
                            .child(
                                div()
                                    .id("enter-toggle")
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .px(px(7.))
                                    .py(px(2.))
                                    .rounded(px(6.))
                                    .text_size(px(10.))
                                    .text_color(theme.fg2)
                                    .cursor_pointer()
                                    .hover(|style| style.text_color(theme.fg0).bg(theme.bg3))
                                    .child(if self.submit_on_enter {
                                        SharedString::from(i18n::t!(
                                            "agent.hint_submit_enter",
                                            "send" => keymap_core::keystroke_label("enter"),
                                            "newline" => keymap_core::keystroke_label("shift-enter"),
                                        ))
                                    } else {
                                        SharedString::from(i18n::t!(
                                            "agent.hint_submit_cmd",
                                            "newline" => keymap_core::keystroke_label("enter"),
                                            "send" => keymap_core::keystroke_label("cmd-enter"),
                                        ))
                                    })
                                    .tooltip(Tooltip::text(
                                        i18n::t!("agent.ime_tip"),
                                        theme.clone(),
                                    ))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _window, cx| {
                                            this.toggle_submit_on_enter(cx)
                                        }),
                                    ),
                            )
                            .child(div().flex_1())
                            .child(if shell_mode {
                                // シェルモードはエージェントの生成中でも走らせる（列に積まず即実行）。
                                div()
                                    .id("shell-run-button")
                                    .px(px(12.))
                                    .py(px(3.))
                                    .rounded(px(6.))
                                    .bg(shell_color)
                                    .cursor_pointer()
                                    .hover(|style| style.opacity(0.85))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.bg0)
                                    .child(SharedString::from(if self.submit_on_enter {
                                        i18n::t!("agent.shell_run_enter", "key" => keymap_core::keystroke_label("enter"))
                                    } else {
                                        i18n::t!("agent.shell_run_cmd", "key" => keymap_core::keystroke_label("cmd-enter"))
                                    }))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _window, cx| this.submit(cx)),
                                    )
                            } else if running {
                                // 実行中は送信ボタンを**停止**に差し替える（Esc と同じくターンを止める。
                                // `!` のコマンドは行の「止める」か Esc で止まる＝このボタンはターン専用）。
                                // 中立の警告色ではなく縁取りにして、識別色の意味を汚さない（§1.3）。
                                div()
                                    .id("stop-button")
                                    .px(px(12.))
                                    .py(px(2.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(theme.fg2)
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg1)
                                    .child(SharedString::from(i18n::t!("agent.stop")))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _window, cx| {
                                            this.cancel_turn(this.active, cx)
                                        }),
                                    )
                            } else {
                                // Zed 流の即時 hover（可逆トランジションはしない＝キビキビ・idle 0%）。
                                div()
                                    .id("send-button")
                                    .px(px(12.))
                                    .py(px(3.))
                                    .rounded(px(6.))
                                    .bg(color)
                                    .cursor_pointer()
                                    .hover(|style| style.opacity(0.85))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.bg0)
                                    .child(SharedString::from(if self.submit_on_enter {
                                        i18n::t!("agent.send_enter", "key" => keymap_core::keystroke_label("enter"))
                                    } else {
                                        i18n::t!("agent.send_cmd", "key" => keymap_core::keystroke_label("cmd-enter"))
                                    }))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _window, cx| this.submit(cx)),
                                    )
                            }),
                    )
                    // 稼働中ライン: 静止点字 + 経過秒 + トークン + live digest + 「esc で中断」。
                    // Claude Code のくるくるに相当するが、**気の利いた動詞は置かない** — 同じ場所に
                    // live digest（実際に走っているツール + plan の進行中項目）を出す方が情報量が上。
                    // 人格はマスコットが担う（出口を 2 つに割らない）。DECISIONS / UI-SPEC §11。
                    .when(running, |parent| {
                        parent.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .pt(px(6.))
                                .text_size(px(10.5))
                                .text_color(theme.fg2)
                                .child(
                                    self.composer_spinner
                                        .clone()
                                        .cached(StyleRefinement::default().size(px(15.))),
                                )
                                .child(SharedString::from(
                                    running_elapsed.map(human_elapsed).unwrap_or_default(),
                                ))
                                // トークンは 0 のときは出さない（ターン開始直後の「0」は情報ゼロ）。
                                // 上部 render_meta には used/max のメーターがあるのでそちらが正。
                                .children(
                                    (running_tokens > 0)
                                        .then(|| SharedString::from(human_tokens(running_tokens))),
                                )
                                .child(
                                    // digest が無いターン（起動直後・思考のみ）は中立語で埋める。
                                    div().flex_1().truncate().text_color(theme.fg1).child(
                                        running_digest.unwrap_or_else(|| {
                                            SharedString::from(i18n::t!("agent.running_thinking"))
                                        }),
                                    ),
                                )
                                .child(SharedString::from(i18n::t!("agent.running_hint"))),
                        )
                    }),
            )
    }
}

impl Focusable for AgentPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.composer.read(cx).focus_handle(cx)
    }
}

impl Render for AgentPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.clone();
        // ウィンドウがアクティブ（このアプリを見ている）時だけマスコットをアニメさせる。
        // 非アクティブへ切替時は GPUI が on_active_status_change→refresh で再描画するので自動で静止に切替わる。
        let active = window.is_window_active();
        let was_visible = self.is_visibly_active();
        self.window_active = active; // 完了音の「非アクティブ時のみ」判定が読む（P2）
        self.last_rendered_at = Some(std::time::Instant::now());
        self.note_thread_on_screen(was_visible, cx);
        // 先頭項目が未確定（末尾へ飛んだ直後）の描画は直前値で組んでいる。この描画の prepaint で
        // 実値が決まるので、固定プロンプト・「前の指示へ」の出し分けを次フレームで確定させる。
        if self.transcript_top_item_pending() {
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        // `/` 補完は composer にフォーカスがある時だけ出す（キーの先取りも composer 経由だけ）。
        let composer_focused = self.composer.read(cx).focus_handle(cx).is_focused(window);
        let caret_blink_enabled = !self.active_thread_running();
        self.composer.update(cx, |composer, cx| {
            composer.set_caret_blink_enabled(caret_blink_enabled, cx);
        });
        if active && self.active_thread_running() {
            self.ensure_second_ticker(cx);
        }
        div()
            .relative() // モデルメニューの絶対配置の基準
            .flex()
            .flex_col()
            .size_full() // 幅は workspace の可変ドックコンテナが決める
            .min_w_0()
            .bg(theme.bg0)
            .text_color(theme.fg0)
            // agent フォーカス時のキー割当（keymap の "AgentPanel" context に一致）。⌘W=スレッド閉じ。
            .key_context("AgentPanel")
            .on_action(cx.listener(Self::on_submit))
            .on_action(cx.listener(Self::open_transcript_search))
            .on_action(cx.listener(Self::on_close_thread))
            // transcript が focus 中の ⌘A。composer focus 中は EditorView 側が先に消費する。
            .on_action(cx.listener(Self::on_select_all_transcript))
            // transcript 選択の ⌘C（composer が空選択で譲った Copy を root で受ける・M13）。
            .on_action(cx.listener(Self::on_copy_selection))
            // Esc = transcript 選択解除／実行中の中断。
            .on_key_down(cx.listener(Self::on_panel_key_down))
            // Agent エリアのどこをクリックしても composer にフォーカス（＝⌘W がスレッドに効く）。
            // 子（タブ/ボタン）が処理した後の bubble で拾う。既に focus 済みなら no-op。
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.focus_composer(window, cx)),
            )
            // composer 上縁ハンドルのドラッグ（root で move/up を拾い、枠外まで追従させる）。
            .on_mouse_move(cx.listener(Self::on_composer_resize_move))
            // transcript のドラッグ選択も root で拾う（composer 上へはみ出しても選択を延ばし、
            // ビュー外なら自動スクロールを起動する）。
            .on_mouse_move(cx.listener(Self::on_transcript_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_composer_resize_end))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_composer_resize_end))
            // 埋め込み時（Fleet の作業ペイン）はペイン側のタブ行がスレッドを持つので描かない。
            .when(!self.embedded, |panel| {
                panel.child(match self.tabs_view {
                    AgentTabsView::Bar => self.render_thread_tabs(cx).into_any_element(),
                    AgentTabsView::List => self.render_thread_list(cx),
                })
            })
            .child(self.render_meta(active, cx))
            // 先頭に見えている回答を求めたユーザー発話を上部に固定（長い回答でも見失わない）。
            .children(self.render_pinned_prompt(cx))
            // エージェントの実行プラン（あれば transcript 上部に常設・M12-9）。
            .children(self.render_plan())
            // transcript は relative コンテナに入れ、右下へ「最新へ」ボタンを浮かべる（scroll 面の外＝
            // ビューポート右下に固定される。中身と一緒にスクロールしない）。
            .child(
                div()
                    .relative()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .child(self.render_transcript(cx))
                    .children(self.render_message_rail(cx))
                    .children(self.render_jump_to_previous_user(cx))
                    .children(self.render_jump_to_latest(cx)),
            )
            // 承認待ちの権限リクエスト（あれば composer の直上に常時表示）。
            .children(self.render_auth_card(cx))
            .children(self.render_permission_card(cx))
            .children(self.render_elicitation_card(cx))
            // 起動してすぐ終わったエージェントの理由（stderr の末尾・画面だけ）。
            .children(self.render_exit_card(cx))
            // セッション断のバナー（再開ボタン）/ 再開の一言。
            .children(self.render_session_banner(cx))
            .children(self.render_queued_prompts(cx))
            // エージェントの目標（`/goal`）は composer の直上に常時（O2）。
            .children(self.render_goal(cx))
            .child(self.render_composer(composer_focused, cx))
            // セレクタのドロップダウンは各ピルの子として描く（render_selector_pill 内）。
            .when(self.context_menu_open, |element| {
                element.child(self.render_context_menu(window, cx))
            })
            // 狭いタブ行とは独立した入力面を最後に重ね、IME・ボタン・Esc を常に見える状態にする。
            .children(self.render_rename_dialog(cx))
            // スレッドの右クリックメニュー（窓の座標で最前面に出す・O15）。
            .children(self.render_thread_menu(cx))
            // transcript のリンクの右クリックメニュー（同じく最前面）。
            .children(self.render_link_menu(cx))
    }
}

// ── 自由関数 ──

/// マスコットの状態（スレッド状態から算出し [`render_mascot`] へ渡す）。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum MascotMotion {
    /// アイドル（待機）＝低頻度（5fps）の居眠りループ。
    Idle,
    /// 生成中＝打鍵ループ。
    Typing,
    /// 思考中（末尾が Thinking ブロック）＝考えるループ。
    Think,
    /// 直近の成功直後＝バンザイ（数秒だけ再生して Idle へ戻る）。
    Celebrate,
    /// 承認待ち＝祈る（手を組んで「頼む…通って」）。
    Plead,
    /// 承認待ちが長引いた＝頬に手であわあわ（より焦る）。
    Worry,
}

struct MascotAtlases {
    idle: Arc<RenderImage>,
    doze: Arc<RenderImage>,
    typing: Arc<RenderImage>,
    think: Arc<RenderImage>,
    celebrate: Arc<RenderImage>,
    plead: Arc<RenderImage>,
    worry: Arc<RenderImage>,
}

/// マスコットの PNG を **バイナリに埋め込む**（`assets/mascot/` から）。
///
/// **実行時にディスクから読んではいけない。** 2026-08-25 まで、ここは
/// `env!("CARGO_MANIFEST_DIR")` を**実行時のパス**として `image::open` に渡していた。
/// これは**ビルド機のパスを焼き込むだけ**なので、配布物は他人の PC で必ず panic する:
///
/// ```text
/// panicked at crates\agent_panel\src\agent_panel.rs:6946:
/// mascot asset D:\a\necoder\necoder\crates\agent_panel/assets/mascot\idle.png:
/// 指定されたパスが見つかりません。 (os error 3)
/// ```
///
/// `D:\a\necoder\necoder` は GitHub Actions ランナーのパス。**v0.1.0 / v0.1.1 の
/// `.dmg` と `.zip` が実際にこれで起動しなかった**（zip をダウンロードして実機で確認）。
/// 開発機ではそのパスが実在するので**手元では絶対に気づけない**種類のバグ。
/// フォント（`necoder/src/main.rs` の `load_fonts`）とアイコン（同 `Assets`）は
/// 最初から `include_bytes!` で埋め込んでいたので、マスコットだけが取り残されていた。
macro_rules! mascot_bytes {
    ($name:literal) => {
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/mascot/",
            $name
        ))
        .as_slice()
    };
}

impl MascotAtlases {
    fn load() -> Self {
        Self {
            idle: load_mascot_atlas("idle.png", mascot_bytes!("idle.png"), 1),
            doze: load_mascot_atlas("doze-strip.png", mascot_bytes!("doze-strip.png"), 15),
            typing: load_mascot_atlas("typing-strip.png", mascot_bytes!("typing-strip.png"), 15),
            think: load_mascot_atlas("think-strip.png", mascot_bytes!("think-strip.png"), 15),
            celebrate: load_mascot_atlas(
                "celebrate-strip.png",
                mascot_bytes!("celebrate-strip.png"),
                15,
            ),
            plead: load_mascot_atlas("plead-strip.png", mascot_bytes!("plead-strip.png"), 15),
            worry: load_mascot_atlas("worry-strip.png", mascot_bytes!("worry-strip.png"), 15),
        }
    }

    fn image(&self, motion: MascotMotion, active: bool) -> &Arc<RenderImage> {
        match (motion, active) {
            (MascotMotion::Idle, false) => &self.idle,
            (MascotMotion::Idle, true) => &self.doze,
            (MascotMotion::Typing, _) => &self.typing,
            (MascotMotion::Think, _) => &self.think,
            (MascotMotion::Celebrate, _) => &self.celebrate,
            (MascotMotion::Plead, _) => &self.plead,
            (MascotMotion::Worry, _) => &self.worry,
        }
    }
}

fn mascot_atlases() -> &'static MascotAtlases {
    static ATLASES: std::sync::OnceLock<MascotAtlases> = std::sync::OnceLock::new();
    ATLASES.get_or_init(MascotAtlases::load)
}

/// 埋め込んだ PNG（`mascot_bytes!`）をフレーム列へ展開する。
///
/// `name` は診断用の表示名だけに使う（**パスとして解決しない**）。ここで panic するのは
/// 「リポジトリに入れた PNG が壊れている」＝ビルド時に確定するプログラミングエラーのときだけで、
/// **実行環境には依存しない**（以前は「ファイルが無い」で落ちていたので環境依存だった）。
fn load_mascot_atlas(name: &str, bytes: &'static [u8], frame_count: usize) -> Arc<RenderImage> {
    let mut source = image::load_from_memory(bytes)
        .unwrap_or_else(|error| panic!("mascot asset {name}: {error}"))
        .into_rgba8();
    // GPUI の RenderImage は BGRA バイト順を期待するため、image が返す RGBA を入れ替える
    // （怠ると R と B が反転して暖色マスコットが青く写る）。参考: gpui elements/img.rs
    for pixel in source.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let frame_width = source.width() / frame_count as u32;
    let mut frames = Vec::with_capacity(frame_count);
    for frame in 0..frame_count {
        let image = image::imageops::crop_imm(
            &source,
            frame as u32 * frame_width,
            0,
            frame_width,
            source.height(),
        )
        .to_image();
        frames.push(image::Frame::new(image));
    }
    Arc::new(RenderImage::new(frames))
}

fn mascot_canvas(motion: MascotMotion, active: bool, height: f32, tick: u64) -> gpui::AnyElement {
    const FRAME_COUNT: usize = 15;
    let width = height * 60.0 / 72.0;
    let image = mascot_atlases().image(motion, active).clone();
    let frame = if active {
        tick as usize % FRAME_COUNT
    } else {
        0
    };
    div()
        .w(px(width))
        .h(px(height))
        .flex_none()
        .child(
            canvas(
                |_bounds, _window, _cx| (),
                move |bounds, (), window, _cx| {
                    let _ =
                        window.paint_image(bounds, bounds, Corners::default(), image, frame, false);
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// 固定サイズの点字スピナー。タイマーが通知するのはこの Entity だけで、親 AgentPanel や
/// transcript の可視 Entry を再構築しない。reduce motion と非アクティブ窓では先頭コマで静止する。
struct BrailleSpinnerView {
    diameter: f32,
    color: Hsla,
    tick: usize,
    ticker: bool,
    last_rendered_at: Option<std::time::Instant>,
}

impl BrailleSpinnerView {
    const FRAMES: [&'static str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

    fn new(diameter: f32, color: Hsla) -> Self {
        Self {
            diameter,
            color,
            tick: 0,
            ticker: false,
            last_rendered_at: None,
        }
    }

    fn set_color(&mut self, color: Hsla, cx: &mut Context<Self>) {
        if self.color != color {
            self.color = color;
            cx.notify();
        }
    }

    fn ensure_ticker(&mut self, cx: &mut Context<Self>) {
        if self.ticker || cx.reduce_motion() {
            return;
        }
        self.ticker = true;
        cx.spawn(async move |spinner, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(100))
                .await;
            let next = spinner.update(cx, |spinner, cx| {
                let visible = !cx.reduce_motion()
                    && spinner
                        .last_rendered_at
                        .is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(350));
                if !visible {
                    spinner.tick = 0;
                    spinner.ticker = false;
                    return false;
                }
                spinner.tick = (spinner.tick + 1) % Self::FRAMES.len();
                cx.notify();
                true
            });
            let Ok(true) = next else {
                break;
            };
        })
        .detach();
    }
}

impl Render for BrailleSpinnerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active = window.is_window_active() && !cx.reduce_motion();
        self.last_rendered_at = Some(std::time::Instant::now());
        if active {
            self.ensure_ticker(cx);
        } else {
            self.tick = 0;
        }
        let outer = self.diameter + 6.0;
        let slot = self.diameter + 4.0;
        div()
            .size(px(outer))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .size(px(slot))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(slot))
                    .line_height(px(slot))
                    .text_color(self.color)
                    .child(Self::FRAMES[self.tick]),
            )
    }
}

/// 固定サイズ・独立 invalidation 境界のマスコット。親 AgentPanel / Workspace を通知せず、
/// 自分の atlas frame だけを居眠り5fps・作業10fpsで再 paint する。
pub struct MascotView {
    motion: MascotMotion,
    active: bool,
    height: f32,
    tick: u64,
    ticker: bool,
    last_rendered_at: Option<std::time::Instant>,
}

impl MascotView {
    pub fn new(height: f32) -> Self {
        Self {
            motion: MascotMotion::Idle,
            active: true,
            height,
            tick: 0,
            ticker: false,
            last_rendered_at: None,
        }
    }

    /// 描画高さ（atlas frame の拡大率）。親の器だけ縮めても絵は切り取られるので、こちらを合わせる。
    fn set_height(&mut self, height: f32, cx: &mut Context<Self>) {
        if (self.height - height).abs() < 0.5 {
            return;
        }
        self.height = height;
        cx.notify();
    }

    fn set_state(&mut self, motion: MascotMotion, active: bool, cx: &mut Context<Self>) {
        let active = active && !cx.reduce_motion();
        let needs_restart = active && !self.ticker;
        if active {
            // 親がこの Entity を実際の View tree に差し込んだ印。非表示中は set_state 自体が来ない。
            self.last_rendered_at = Some(std::time::Instant::now());
        }
        if self.motion == motion && self.active == active && !needs_restart {
            return;
        }
        self.motion = motion;
        self.active = active;
        if !active {
            self.tick = 0;
        }
        cx.notify();
    }

    pub fn set_fleet_state(
        &mut self,
        any_blocked: bool,
        blocked_long: bool,
        any_working: bool,
        active: bool,
        cx: &mut Context<Self>,
    ) {
        let motion = if blocked_long {
            MascotMotion::Worry
        } else if any_blocked {
            MascotMotion::Plead
        } else if any_working {
            MascotMotion::Typing
        } else {
            MascotMotion::Idle
        };
        self.set_state(motion, active, cx);
    }

    fn ensure_ticker(&mut self, cx: &mut Context<Self>) {
        if self.ticker || !self.active {
            return;
        }
        self.ticker = true;
        cx.spawn(async move |mascot, cx| loop {
            let next_delay = mascot.update(cx, |mascot, cx| {
                let visible = mascot.active
                    && mascot
                        .last_rendered_at
                        .is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(750));
                if !visible {
                    mascot.ticker = false;
                    return None;
                }
                mascot.tick = mascot.tick.wrapping_add(1);
                cx.notify();
                Some(std::time::Duration::from_millis(
                    if mascot.motion == MascotMotion::Idle {
                        200
                    } else {
                        100
                    },
                ))
            });
            let Ok(Some(delay)) = next_delay else {
                break;
            };
            cx.background_executor().timer(delay).await;
        })
        .detach();
    }
}

impl Render for MascotView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active = window.is_window_active() && self.active && !cx.reduce_motion();
        if active != self.active {
            self.active = active;
        }
        self.last_rendered_at = Some(std::time::Instant::now());
        if active {
            self.ensure_ticker(cx);
        }
        mascot_canvas(self.motion, active, self.height, self.tick)
    }
}

/// スレッド表示の初期モード。**開発用 `NECODER_TABS_VIEW` を最優先**（list/bar・スクショ検証用）、
/// 無ければ**保存値**（settings.json の `agent_tabs_view`）、それも無ければ Bar。
fn initial_tabs_view(setting: &str) -> AgentTabsView {
    match std::env::var("NECODER_TABS_VIEW").ok().as_deref() {
        Some("list") => AgentTabsView::List,
        Some("bar") => AgentTabsView::Bar,
        _ if setting == "list" => AgentTabsView::List,
        _ => AgentTabsView::Bar,
    }
}

/// 折り畳んだ Thinking の 1 行プレビュー（先頭行を ~64 文字で切る。続きがあれば … を付す）。
fn thought_preview(text: &str) -> SharedString {
    let first_line = text.lines().next().unwrap_or("").trim();
    let preview: String = first_line.chars().take(64).collect();
    let truncated = first_line.chars().count() > 64 || text.lines().nth(1).is_some();
    if truncated {
        format!("{preview}…").into()
    } else {
        preview.into()
    }
}

/// 生成中の思考の 1 行プレビュー = **いま書いている末尾**。先頭行を出す [`thought_preview`] だと
/// 2 行目以降を書いている間ずっと表示が止まって見えるため、最後の非空行の末尾 64 文字を出す。
fn thought_live_preview(text: &str) -> SharedString {
    let last_line = text
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let length = last_line.chars().count();
    if length > 64 {
        let tail: String = last_line.chars().skip(length - 64).collect();
        format!("…{tail}").into()
    } else {
        last_line.to_string().into()
    }
}

/// 生成中の Markdown から、末尾の「GFM 表の区切り行になりかけ」（`|---|--` など）を隠す。
/// 区切り行は揃うまで直前のヘッダ行と同じ段落の 2 行目として描かれ、揃った瞬間に表（ヘッダ 1 行）へ
/// 再解釈されて高さが縮む＝末尾追従中の transcript が一瞬下へ動く。改行が届くまで伏せておけば
/// 「段落 1 行 → 表」と高さは増える一方になる。
fn hold_back_partial_table_delimiter(text: SharedString) -> SharedString {
    let Some(line_start) = text.rfind('\n').map(|index| index + 1) else {
        return text;
    };
    let last_line = text[line_start..].trim();
    let is_delimiter_fragment = !last_line.is_empty()
        && last_line
            .chars()
            .all(|character| matches!(character, '|' | '-' | ':' | ' '));
    let follows_table_header = text[..line_start]
        .lines()
        .next_back()
        .is_some_and(|line| line.contains('|'));
    if is_delimiter_fragment && follows_table_header {
        text[..line_start].to_string().into()
    } else {
        text
    }
}

/// スレッド状態ドット（タブ / List / beacon / レール / フッター / ⌘O で共用・#）。**色相は常にスレッド
/// 識別色**（UI-SPEC §1.3）で、状態は形で見せる（色を状態に使わない・mock のグリフに準拠）:
/// Idle=淡（○）/ Working=**回る点字**（⠋・生成中の可視化）/ Done=リング（✓）/ Blocked=**半円**（◐・中断 Done は中空）。
/// 動きは Working スピナーとマスコットに限り、他状態のドットは静止する。
/// リング枠のスペースは常に確保し、状態が変わってもレイアウトが揺れないようにする。
pub fn activity_dot(
    id: impl Into<gpui::ElementId>,
    diameter: f32,
    color: Hsla,
    activity: ThreadActivity,
) -> gpui::AnyElement {
    // Working = 回る点字スピナー（herdr 由来の形・色はスレッド識別色のまま＝§1.3 維持）。
    if matches!(activity, ThreadActivity::Working) {
        return working_spinner(id, diameter, color);
    }
    let half = matches!(activity, ThreadActivity::Blocked); // 承認待ち = 半円（mock ◐）
    let dim = matches!(activity, ThreadActivity::Idle);
    let hollow = matches!(activity, ThreadActivity::Done { interrupted: true });

    let dot = if half {
        // 承認待ち（Blocked）= 半円（ドーム・底辺が直径）。状態を「色」でなく「形」で示す（§1.3・mock ◐）。
        // 角丸半径は小径で潰れる（7px で横カプセル化）ので、**フル円を高さ半分の箱で clip**して上半分だけ
        // 見せる＝どのサイズでもくっきり半円。フレーム内で縦中央に載る。
        div()
            .w(px(diameter))
            .h(px(diameter / 2.0))
            .overflow_hidden()
            .flex_none()
            .child(
                div()
                    .size(px(diameter))
                    .rounded(px(diameter / 2.0))
                    .bg(color),
            )
    } else {
        let base = div()
            .size(px(diameter))
            .rounded(px(diameter / 2.0))
            .flex_none();
        if hollow {
            base.border_1().border_color(color) // 中断で終わった Done は中空（塗り無し・輪郭のみ）
        } else {
            base.bg(color)
        }
    };

    let outer = diameter + 6.0;
    let framed = div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(outer))
        .child(dot);

    if dim {
        framed.opacity(0.35).into_any_element()
    } else {
        framed.into_any_element()
    }
}

/// Working の点字スピナー。「生成中」の主表示なので**回す**（他状態のドットは静止・動きの主役は
/// マスコット）。`with_animation` の repeat で、この要素が描かれている間だけ回る＝Idle へ遷移して
/// activity_dot が別グリフに変わればアニメも止まり idle 0% を保つ。外枠は `activity_dot` と同寸で
/// 状態遷移してもレイアウト不変。`id` はドット毎に一意（複数スピナーを独立に回すため）。
pub fn working_spinner(
    id: impl Into<gpui::ElementId>,
    diameter: f32,
    color: Hsla,
) -> gpui::AnyElement {
    // 点字 10 コマ（U+280B 系）を一定周期で送る。delta 0→1 の repeat をコマ番号へ量子化する。
    const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    let outer = diameter + 6.0; // activity_dot と同じリング枠寸
    let slot = diameter + 4.0; // 1 コマの箱（グリフを中央寄せ）
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(outer))
        .child(
            div()
                .w(px(slot))
                .h(px(slot))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(slot))
                .line_height(px(slot))
                .text_color(color)
                .with_animation(
                    id.into(),
                    Animation::new(std::time::Duration::from_millis(900))
                        .repeat()
                        .with_max_fps(10.0),
                    |element, delta| {
                        let frame = ((delta * FRAMES.len() as f32) as usize).min(FRAMES.len() - 1);
                        element.child(FRAMES[frame])
                    },
                ),
        )
        .into_any_element()
}

/// スレッドが話すエージェントのブランドアイコン（タブ / List 行 / composer のエージェントピル・選択メニュー用）。ブランド在庫が無いものは
/// モノグラム角丸で代替（設定画面と同じ見た目・出所は `AgentKind::brand`）。アイコン＝「どのエージェントか」
/// の識別で、スレッド色（＝どのスレッドか）とは別軸。svg は親の text_color を継承しないので直接指定する。
pub fn agent_badge(label: &str, size: f32) -> gpui::AnyElement {
    // 組み込みでない名前は設定で足したエージェント（H1）: 名前の頭文字と 1 色の地（設定画面と同じ）。
    let (icon, monogram, brand) = AgentKind::by_label(label)
        .map(|agent| {
            let (icon, monogram, brand) = agent.brand();
            (icon, monogram.to_string(), brand)
        })
        .unwrap_or_else(|| {
            (
                None,
                acp_client::custom::monogram_for(label),
                acp_client::custom::CUSTOM_BRAND_COLOR,
            )
        });
    match icon {
        Some(path) => svg()
            .path(path)
            .size(px(size))
            .flex_none()
            .text_color(gpui::rgb(brand))
            .into_any_element(),
        None => div()
            .flex_none()
            .size(px(size))
            .rounded(px(4.))
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgb(brand))
            .text_size(px(size * 0.55))
            .font_weight(FontWeight::BOLD)
            .text_color(gpui::white())
            .child(SharedString::from(monogram))
            .into_any_element(),
    }
}

/// 指定カテゴリの広告設定の選択肢名一覧（無ければ `None`＝静的既定にフォールバック）。
/// value_id を広告の表示名へ引き直す（描画専用）。広告がまだ無ければ value_id をそのまま出し、
/// 値も無ければ [`SELECTOR_UNSET`]。**引けなかったことを表示名の捏造で隠さない**のが要点。
fn label_for(choices: &[SelectorChoice], value: &SharedString) -> SharedString {
    if let Some(choice) = choices.iter().find(|choice| &choice.value == value) {
        return choice.label.clone();
    }
    if value.is_empty() {
        SharedString::from(SELECTOR_UNSET)
    } else {
        value.clone()
    }
}

/// エージェントの選択肢: ログイン済みの組み込み + 設定で足したエージェント（H1）。使わないものは除いてある。
/// 明示既定/復元値は、起動直後の背景認証確認より強い。現在値（`current`・空なら足さない）を選択肢から消さない。
fn agent_choices(current: SharedString, cx: &App) -> Vec<SelectorChoice> {
    let mut options: Vec<SelectorChoice> = settings::selectable_agent_labels(cx)
        .into_iter()
        .map(|label| SelectorChoice {
            value: label.clone(),
            label,
        })
        .collect();
    if !current.is_empty() && !options.iter().any(|choice| choice.value == current) {
        options.insert(
            0,
            SelectorChoice {
                value: current.clone(),
                label: current,
            },
        );
    }
    options
}

fn config_choices(configs: &[ConfigOption], category: ConfigCategory) -> Vec<SelectorChoice> {
    configs
        .iter()
        .find(|config| config.category == category)
        .map(|config| {
            config
                .choices()
                .iter()
                .map(|choice| SelectorChoice {
                    value: SharedString::from(choice.value_id.clone()),
                    label: SharedString::from(choice.name.clone()),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 選んだ **value_id** を `session/set_config_option` で送る（広告設定 + セッションがある時のみ）。
/// 広告が無ければ何もしない（＝この区分をエージェントが持っていない）。
fn send_set_config(thread: &Thread, category: ConfigCategory, value_id: &SharedString) {
    let Some(config) = thread
        .configs
        .iter()
        .find(|config| config.category == category)
    else {
        return;
    };
    // `value_id` は広告された綴りそのもの。逆引きしないので「引けなくて無送信」が起きない。
    if let Some(command_tx) = &thread.command_tx {
        command_tx
            .unbounded_send(SessionCommand::SetConfig {
                config_id: config.config_id.clone(),
                value: ConfigValue::Id(value_id.to_string()),
            })
            .ok();
    }
}

/// 権限リクエストの 1 選択肢ボタン。種類でスタイルを変える（許可=スレッド色 / 拒否=中立）。
/// クリックで [`AgentPanel::answer_permission`] に添字を渡す。
/// 長いラベルを中央省略で丸める（`Always Allow access to /very/long/path` 等）。
/// パスは頭も尻も意味を持つので中央を落とす。全文は tooltip で見せる。
fn ellipsize_middle(text: &str, max_chars: usize) -> SharedString {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        return SharedString::from(text.to_string());
    }
    let head = max_chars / 2;
    let tail = max_chars - head - 1;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(chars[chars.len() - tail..].iter());
    SharedString::from(out)
}

/// 承認ボタン 1 個。ラベルは ACP エージェントが決める（長さの上限が無い）ため、
/// ドック幅でもカードからはみ出さないよう中央省略する。
const PERMISSION_LABEL_MAX_CHARS: usize = 42;

fn permission_button(
    index: usize,
    option: &PermissionChoice,
    color: Hsla,
    theme: &Theme,
    cx: &mut Context<AgentPanel>,
) -> gpui::AnyElement {
    let label = ellipsize_middle(&option.label, PERMISSION_LABEL_MAX_CHARS);
    let truncated = label.as_ref() != option.label;
    let base = div()
        .id(("permission-option", index))
        .flex()
        .flex_none()
        .items_center()
        .px(px(11.))
        .py(px(3.))
        .rounded(px(6.))
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .child(label)
        .when(truncated, |element| {
            element.tooltip(Tooltip::text(option.label.clone(), theme.clone()))
        })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _window, cx| this.answer_permission(index, cx)),
        );
    // 許可系はスレッド色で前に出す。拒否/未知は中立（罫線）でホバー時に意味色。
    match option.kind {
        PermissionKind::Allow => base
            .bg(color)
            .text_color(theme.bg0)
            .hover(|style| style.opacity(0.85))
            .into_any_element(),
        PermissionKind::AllowAlways => base
            .border_1()
            .border_color(color.alpha(0.7))
            .text_color(color)
            .hover(|style| style.bg(theme.bg3))
            .into_any_element(),
        PermissionKind::Reject | PermissionKind::RejectAlways => base
            .border_1()
            .border_color(theme.border)
            .text_color(theme.fg1)
            .hover(|style| style.text_color(theme.err).border_color(theme.err))
            .into_any_element(),
        PermissionKind::Other => base
            .border_1()
            .border_color(theme.border)
            .text_color(theme.fg1)
            .hover(|style| style.text_color(theme.fg0))
            .into_any_element(),
    }
}

/// 差分の色調（追加=ok / 削除=err / 文脈=fg2。テキスト色のみ・面塗りはしない＝UI-SPEC の色規律）。
#[derive(Clone, Copy)]
enum DiffTone {
    Context,
    Removed,
    Added,
}

/// 編集差分 1 件を表示する（ファイルパス + コンパクトな行差分）。mono。
fn render_diff(diff: &PermissionDiff, theme: &Theme, code_font: SharedString) -> impl IntoElement {
    let lines = compact_line_diff(diff.old_text.as_deref(), &diff.new_text);
    let body = div()
        .flex()
        .flex_col()
        .rounded(px(6.))
        .bg(theme.bg1)
        .border_1()
        .border_color(theme.border)
        .overflow_hidden()
        .child(
            div()
                .px(px(9.))
                .py(px(4.))
                .border_b_1()
                .border_color(theme.border)
                .font_family(code_font.clone())
                .text_size(px(10.5))
                .text_color(theme.fg1)
                .child(SharedString::from(diff.path.clone())),
        );
    let mut rows = div()
        .flex()
        .flex_col()
        .px(px(9.))
        .py(px(5.))
        .font_family(code_font.clone())
        .text_size(px(11.));
    for (tone, text) in lines {
        let (prefix, tone_color) = match tone {
            DiffTone::Context => (" ", theme.fg2),
            DiffTone::Removed => ("−", theme.err),
            DiffTone::Added => ("+", theme.ok),
        };
        rows = rows.child(
            div()
                .text_color(tone_color)
                .child(format!("{prefix} {text}")),
        );
    }
    body.child(rows)
}

/// 変更前後の全文から共通の前後を刈り取ってコンパクトな差分行を作る（プレビュー用）。
/// 単一領域の編集（Claude の典型）に十分。複数領域は中間を 1 ブロックにまとめる近似。
fn compact_line_diff(old: Option<&str>, new: &str) -> Vec<(DiffTone, String)> {
    const CONTEXT: usize = 2;
    const MAX_SIDE: usize = 14; // removed/added 各最大行
    let new_lines: Vec<&str> = new.lines().collect();
    let Some(old) = old else {
        // 新規ファイル: 全部 Added（cap）。
        return cap_lines(&new_lines, DiffTone::Added, MAX_SIDE);
    };
    let old_lines: Vec<&str> = old.lines().collect();

    let mut prefix = 0;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < old_lines.len().saturating_sub(prefix)
        && suffix < new_lines.len().saturating_sub(prefix)
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let removed = &old_lines[prefix..old_lines.len() - suffix];
    let added = &new_lines[prefix..new_lines.len() - suffix];

    let mut out = Vec::new();
    // 先行コンテキスト（prefix 末尾の CONTEXT 行）。
    for line in &old_lines[prefix.saturating_sub(CONTEXT)..prefix] {
        out.push((DiffTone::Context, line.to_string()));
    }
    out.extend(cap_lines(removed, DiffTone::Removed, MAX_SIDE));
    out.extend(cap_lines(added, DiffTone::Added, MAX_SIDE));
    // 後続コンテキスト（suffix 先頭の CONTEXT 行）。
    for line in old_lines[old_lines.len() - suffix..].iter().take(CONTEXT) {
        out.push((DiffTone::Context, line.to_string()));
    }
    out
}

/// 行群を tone 付きで最大 `max` 行まで。超過分は「… （他 N 行）」でまとめる。
fn cap_lines(lines: &[&str], tone: DiffTone, max: usize) -> Vec<(DiffTone, String)> {
    let mut out: Vec<(DiffTone, String)> = lines
        .iter()
        .take(max)
        .map(|line| (tone, line.to_string()))
        .collect();
    if lines.len() > max {
        out.push((tone, i18n::t!("agent.more_lines", "n" => lines.len() - max)));
    }
    out
}

/// トークン数を人間可読に（`23400` → `23.4k` / `200000` → `200k`）。
pub fn human_tokens(count: u32) -> String {
    if count < 1000 {
        return count.to_string();
    }
    let thousands = count as f32 / 1000.0;
    if (thousands.fract()).abs() < 0.05 {
        format!("{}k", thousands.round() as u32)
    } else {
        format!("{thousands:.1}k")
    }
}

/// 経過秒を時・分付きで（`45` → `45s` / `83` → `1m 23s` / `3723` → `1h 2m 3s`）。
fn human_elapsed(secs: u64) -> String {
    let hours = secs / 3600;
    let minutes = secs % 3600 / 60;
    let seconds = secs % 60;
    if hours > 0 {
        format!("{hours}h {minutes}m {seconds}s")
    } else if minutes > 0 {
        format!("{minutes}m {seconds}s")
    } else {
        format!("{seconds}s")
    }
}

/// 新しいスレッドのエージェント（表示名）= 既定のエージェント（[`settings::default_agent`]）。
/// 使うエージェントが 1 つも無いときは一覧の先頭を名前だけ入れる — 起こそうとした時点で
/// [`AgentPanel::start_session`] が「使うエージェントがありません」と断る（黙って起こさない）。
fn default_agent_name(cx: &App) -> SharedString {
    match settings::default_agent(cx) {
        Some(agent) => SharedString::from(agent.label().to_string()),
        None => SharedString::from(
            settings::agent_catalog(cx)
                .labels()
                .into_iter()
                .next()
                .unwrap_or_default(),
        ),
    }
}

/// エージェントを起動できない理由の文。足したエージェントの理由（[`acp_client::LaunchError`]）は
/// 言葉にし、それ以外（SSH が切れていて探せない等）は「探せません: 原因」にする。
fn launch_error_text(error: &anyhow::Error) -> String {
    use acp_client::deploy::DeployError;
    use acp_client::LaunchError;
    match error.downcast_ref::<LaunchError>() {
        Some(LaunchError::NotInRegistry { id }) => {
            i18n::t!("agent.err_launch_not_in_registry", "id" => id)
        }
        Some(LaunchError::NoDistribution { platform }) => i18n::t!(
            "agent.err_launch_no_distribution",
            "platform" => platform.as_deref().unwrap_or("?")
        ),
        Some(LaunchError::NeedsNode) => i18n::t!("agent.err_launch_needs_node"),
        Some(LaunchError::NeedsUv) => i18n::t!("agent.err_launch_needs_uv"),
        Some(LaunchError::BinaryOnRemote) => i18n::t!("agent.err_launch_binary_on_remote"),
        Some(LaunchError::NotDeployed) => i18n::t!("agent.err_launch_not_deployed"),
        Some(LaunchError::Deploy(DeployError::Download { url, reason })) => i18n::t!(
            "agent.err_deploy_download",
            "url" => url,
            "reason" => reason
        ),
        Some(LaunchError::Deploy(DeployError::ChecksumMismatch { expected, actual })) => i18n::t!(
            "agent.err_deploy_checksum",
            "expected" => expected,
            "actual" => actual
        ),
        Some(LaunchError::Deploy(DeployError::UnsafeArchive(entry))) => {
            i18n::t!("agent.err_deploy_unsafe", "entry" => entry)
        }
        Some(LaunchError::Deploy(other)) => {
            i18n::t!("agent.err_deploy_other", "reason" => other.to_string())
        }
        None => i18n::t!("agent.err_agent_lookup", "message" => &format!("{error:#}")),
    }
}

/// セッションが失敗した時に transcript へ残す 1 行。起動してすぐ終わった時（[`acp_client::AgentExited`]）
/// は終わり方だけを書き、**stderr は入れない**（transcript は保存される・stderr は秘密が混ざり得るので
/// カードで画面にだけ出す）。それ以外は `{:#}` で anyhow の原因鎖まで出す（例: 「ACP セッションが
/// 異常終了: ACP initialize が 30 秒応答しません（無言ハング）」）。`to_string()` だと上位 context だけに
/// なりハンドシェイクの無言ハングが埋もれるため。
fn session_error_text(error: &anyhow::Error) -> String {
    if let Some(rejected) = error.downcast_ref::<acp_client::connections::ProviderRejected>() {
        return i18n::t!(
            "agent.connection_provider_rejected",
            "connection" => &rejected.connection,
            "reason" => &rejected.reason
        );
    }
    match error.downcast_ref::<acp_client::AgentExited>() {
        Some(exited) => i18n::t!("agent.err_agent_exited", "status" => exit_status_text(exited)),
        None => format!("{error:#}"),
    }
}

/// 終わり方の言葉（終了コード N / シグナル N / 分からない）。
fn exit_status_text(exited: &acp_client::AgentExited) -> String {
    match (exited.code, exited.signal) {
        (Some(code), _) => i18n::t!("agent.exit_code", "code" => code),
        (None, Some(signal)) => i18n::t!("agent.exit_signal", "signal" => signal),
        (None, None) => i18n::t!("agent.exit_unknown"),
    }
}

/// binary を置いた後に transcript へ出す知らせ（照合した / 検証の値が無かった・手元の古い版で起こした）。
fn deploy_notes(outcome: &acp_client::DeployOutcome) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(newer) = &outcome.fallback_from {
        notes.push(i18n::t!(
            "agent.deploy_fallback",
            "new" => newer,
            "version" => &outcome.version
        ));
    } else if outcome.verified {
        notes.push(i18n::t!("agent.deploy_verified"));
    }
    if !outcome.verified {
        notes.push(i18n::t!("agent.deploy_unverified"));
    }
    notes
}

/// `settings.json` の `agent_servers.<id>` を acp_client の言葉へ写す。
///
/// 設定スキーマ（`type: custom` / `type: registry`）を知っているのはこの層まで。acp_client 側は
/// 「コマンドを差し替えるか / env を足すだけか」だけを受け取る（依存方向を増やさない）。
fn agent_server_override(agent_id: &str, cx: &App) -> Option<acp_client::AgentOverride> {
    let setting = settings::get(cx).agent_servers.get(agent_id)?.clone();
    Some(match setting {
        settings_core::AgentServerSetting::Custom {
            command, args, env, ..
        } => acp_client::AgentOverride {
            command: Some(command),
            args,
            env,
        },
        settings_core::AgentServerSetting::Registry { env, .. } => acp_client::AgentOverride {
            command: None,
            args: Vec::new(),
            env,
        },
    })
}

/// 「聞かずに進める」権限モードの id か（O16）。Claude Code の `bypassPermissions`（と同じく bypass を
/// 名に持つもの）、Qwen Code の `yolo`、Codex の `full-access`。この id のスレッドは、エージェントが
/// それでも許可を聞いてきたら UI でも自動で許可する（モード切替のレースの窓で止めない）。
/// 確認カードの題名。コネクタの道具は `Gmail · list_labels` の形で見せる（内部名を読ませない）。
fn connector_card_title(title: &SharedString) -> SharedString {
    match settings_core::parse_connector_tool(title) {
        Some((key, tool)) => {
            let service = key
                .strip_prefix("claude_ai_")
                .unwrap_or(key)
                .replace('_', " ");
            SharedString::from(format!("{service} · {tool}"))
        }
        None => title.clone(),
    }
}

fn is_bypass_mode(mode_id: &str) -> bool {
    let lowered = mode_id.to_lowercase();
    lowered.contains("bypass")
        || lowered == "yolo"
        || matches!(lowered.as_str(), "full-access" | "agent-full-access")
}

/// 広告されたモードのうち「聞かずに進める」もの（広告の順で最初の 1 つ）。無ければ `None`。
fn bypass_mode_among(modes: &[(SharedString, SharedString)]) -> Option<SharedString> {
    modes
        .iter()
        .map(|(id, _)| id)
        .find(|id| is_bypass_mode(id))
        .cloned()
}

/// その agent で最後に選んだ value_id を 1 つ引く（`agent_config_defaults[agent_id][config_id]`）。
/// 未選択なら空。**別 vendor の綴りへフォールバックしない** — 当てずっぽうの綴りは広告と一致せず、
/// 一致しない値は結局エージェント既定に落ちるので、嘘の候補を挟むだけ無駄で紛らわしい。
fn agent_sticky_value(agent_label: &str, config_id: &str, cx: &App) -> SharedString {
    let Some(agent) = settings::agent_by_label(cx, agent_label) else {
        return SharedString::default();
    };
    settings::get(cx)
        .agent_config_defaults
        .get(agent.id())
        .and_then(|defaults| defaults.get(config_id))
        .filter(|value| !value.is_empty())
        .map(|value| SharedString::from(value.clone()))
        .unwrap_or_default()
}

/// 指定 agent の sticky（モデル/思考量/モード）をスレッドへ載せる。Agent ピル切替と新規スレッド生成が
/// 共有する。`thread.agent` は呼び出し側で確定済みにしておく（この関数は agent を変えない）。
///
/// 未選択なら**空を入れる**のが要点。前の agent の value_id（別 vendor の語彙）を残すと、次の広告で
/// 一致せず「提供されない選択」として弾かれるだけなので、持ち越さず白紙に戻す。
fn apply_agent_sticky(thread: &mut Thread, cx: &App) {
    let agent = thread.agent.clone();
    thread.model = agent_sticky_value(agent.as_ref(), "model", cx);
    thread.effort = agent_sticky_value(agent.as_ref(), "effort", cx);
    thread.permission_mode = agent_sticky_value(agent.as_ref(), "mode", cx);
    thread.current_mode_id = thread.permission_mode.clone();
    thread.options = agent_sticky_options(agent.as_ref(), cx);
    thread.options_in_flight.clear();
}

/// その agent で覚えた、モデル・思考量・権限モードの外の設定（Fast mode 等）。
/// `agent_config_defaults[agent_id]` のうち necoder の区分の鍵（`model` / `effort` / `mode`）以外で、
/// 鍵はエージェントの config_id（`fast`）、値は保存形（[`ConfigValue::to_stored`]）。
fn agent_sticky_options(agent_label: &str, cx: &App) -> BTreeMap<String, String> {
    let Some(agent) = settings::agent_by_label(cx, agent_label) else {
        return BTreeMap::new();
    };
    settings::get(cx)
        .agent_config_defaults
        .get(agent.id())
        .map(|defaults| {
            defaults
                .iter()
                .filter(|(key, value)| !is_category_sticky_key(key) && !value.is_empty())
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// `agent_config_defaults` の鍵のうち、necoder の区分（[`Selector::config_id`]）の物か。
/// その他の設定はエージェントの config_id を鍵にするので、同じ綴りの設定は区分の側が持つ。
fn is_category_sticky_key(key: &str) -> bool {
    [Selector::Mode, Selector::Model, Selector::Effort]
        .iter()
        .any(|selector| selector.config_id() == Some(key))
}

/// 広告の「その他の設定」（Fast mode 等）の今の値をスレッドへ写す。モデル・思考量と違い、食い違っても
/// 送り直さない — エージェントが自分で戻した値（Fast mode が使えないプラン等）に言い返すと、知らせの
/// たびに送り合いになる。人が変えて返事待ちの設定は、ターン中は写さない（ターン中の変更はターンが
/// 終わってから送られる＝それまでの広告は変える前の値）。
fn adopt_advertised_options(thread: &mut Thread) {
    for config in thread
        .configs
        .iter()
        .filter(|config| config.category == ConfigCategory::Other)
    {
        let advertised = config.current().to_stored();
        if thread.options_in_flight.contains(&config.config_id) {
            let confirmed = thread.options.get(&config.config_id) == Some(&advertised);
            if !confirmed && thread.running {
                continue;
            }
            thread.options_in_flight.remove(&config.config_id);
        }
        thread.options.insert(config.config_id.clone(), advertised);
    }
}

/// 新規スレッドへ「前回選んだ状態」を載せる（2026-07-27 ユーザー要望「前に設定した状態を保持して」）。
/// エージェント＝グローバル既定（Settings 画面でだけ変わる・§8）。モデル/思考量/モード＝**その agent で
/// ピルで選んだ最後の value_id**（`select_option` が `agent_config_defaults` へ書き戻す）。
fn apply_thread_defaults(thread: &mut Thread, cx: &App) {
    thread.agent = default_agent_name(cx);
    apply_agent_sticky(thread, cx);
}

fn turn_from_entry(entry: &Entry) -> (&'static str, String) {
    match entry {
        Entry::User(text) => ("user", text.to_string()),
        Entry::AutoPrompt(auto) => (auto_prompt::AUTO_PROMPT_ROLE, auto.wire()),
        Entry::Thinking(text) => ("thinking", text.to_string()),
        Entry::Step { tool, .. } => ("step", tool.to_string()),
        Entry::Agent(text) => ("agent", text.to_string()),
        Entry::Checkpoint { id, label } => ("checkpoint", format!("{id}\t{label}")),
        Entry::Notice(text) => ("notice", text.to_string()),
        Entry::Shell(run) => ("shell", run.stored_content()),
    }
}

fn copy_entry(entry: &Entry) -> Entry {
    match entry {
        Entry::Shell(run) => {
            if let Some(copy) = run.copied() {
                return Entry::Shell(Box::new(copy));
            }
        }
        _ => match serde_json::to_value(entry).and_then(serde_json::from_value) {
            Ok(copy) => return copy,
            Err(error) => eprintln!("transcript の行を複製できない（保存の形で写す）: {error:#}"),
        },
    }
    let (role, content) = turn_from_entry(entry);
    entry_from_turn((role.to_string(), content))
}

/// storage の1 turn 行 (role, content) を [`Entry`] へ（起動時の復元と履歴からの復元・#5）。
fn entry_from_turn((role, content): (String, String)) -> Entry {
    match role.as_str() {
        "user" => Entry::User(content.into()),
        auto_prompt::AUTO_PROMPT_ROLE => auto_prompt::stored_auto_prompt(content),
        "thinking" => Entry::Thinking(content.into()),
        "notice" => Entry::Notice(content.into()),
        "step" => Entry::Step {
            id: None,
            tool: content.into(),
            args: SharedString::default(),
            result: None,
            result_lines: 0,
            diffs: Vec::new(),
            parent: None,
        },
        "checkpoint" => {
            let (id, label) = content.split_once('\t').unwrap_or(("0", "checkpoint"));
            Entry::Checkpoint {
                id: id.parse().unwrap_or(0),
                label: label.to_string().into(),
            }
        }
        // `!` の行（走っている途中で保存した物は「中断」として読む）。読めなければ本文のまま出す。
        "shell" => match shell::ShellRun::from_stored(&content) {
            Some(run) => Entry::Shell(Box::new(run)),
            None => Entry::Agent(content.into()),
        },
        _ => Entry::Agent(content.into()),
    }
}

/// storage の1スレッドを復元する（履歴オープン・#5）。id/name/色から Thread を作り直近 turn を積む。
/// entries から「頼んだこと」を引く（復元経路・`turns` の**最後の user 発話**）。
/// 送信時は [`AgentPanel::send_prompt_text`] が直接書くので、ここは復元のためだけにある。
fn last_prompt_from_entries(entries: &[Entry]) -> Option<SharedString> {
    entries.iter().rev().find_map(|entry| match entry {
        Entry::User(text) => Some(text.clone()),
        _ => None,
    })
}

/// 復元で transcript に積む turn の数（直近から）。全文検索の一致がこれより前にある時だけ広げる。
const RESTORED_TURNS: i64 = 200;

fn thread_from_storage(
    storage: &storage::Storage,
    id: &str,
    name: &str,
    color_index: usize,
    turn_limit: i64,
    cx: &App,
) -> Thread {
    let mut thread = Thread::empty(name.to_string(), color_index);
    // 復元スレッドも「前回選んだモデル/思考量」で開く（毎回 fable-5/high に戻らない）。
    apply_thread_defaults(&mut thread, cx);
    thread.id = id.to_string();
    let turns = storage
        .load_recent_turns(id, turn_limit)
        .unwrap_or_default();
    thread.entries = turns.into_iter().map(entry_from_turn).collect();
    thread.persisted_entries = thread.entries.len();
    // 「頼んだこと」は復元時に turns の最後の user 発話から引き直す（DB に列を足さない）。
    thread.last_prompt = last_prompt_from_entries(&thread.entries);
    thread.acp_session_id = storage
        .load_thread_sessions()
        .unwrap_or_default()
        .into_iter()
        .find(|(thread_id, _)| thread_id == id)
        .map(|(_, session_id)| session_id);
    // 人が付けた名前は、履歴から開き直してもエージェントの会話名で上書きしない（O2）。
    thread.name_is_custom = storage
        .load_custom_named_threads()
        .unwrap_or_default()
        .iter()
        .any(|thread_id| thread_id == id);
    thread.muted = muted_thread_ids(storage).iter().any(|muted| muted == id);
    restore_unseen_mark(&mut thread, &unseen_thread_marks(storage));
    thread
}

/// 未確認の印（スレッド id と、中断・失敗で終わったか）。読めなければ印なしで始める。
fn unseen_thread_marks(storage: &storage::Storage) -> Vec<(String, bool)> {
    match storage.load_unseen_threads() {
        Ok(marks) => marks,
        Err(error) => {
            eprintln!("未確認の印を読めない（印なしで始めます）: {error:#}");
            Vec::new()
        }
    }
}

fn restore_unseen_mark(thread: &mut Thread, marks: &[(String, bool)]) {
    let mark = marks
        .iter()
        .find(|(thread_id, _)| *thread_id == thread.id)
        .map(|(_, interrupted)| {
            if *interrupted {
                TurnEnd::Interrupted
            } else {
                TurnEnd::Completed
            }
        });
    thread.done = mark;
    thread.persisted_unseen = mark;
}

/// ミュート中のスレッド id（O12）。読めなければ「全部鳴る」に倒す（黙って通知を消すよりまし）。
fn muted_thread_ids(storage: &storage::Storage) -> Vec<String> {
    match storage.load_muted_threads() {
        Ok(ids) => ids,
        Err(error) => {
            eprintln!("スレッドのミュートを読めない（全部鳴る扱い）: {error:#}");
            Vec::new()
        }
    }
}

/// offscreen 検証プローブはモック transcript（markdown/Step 描画）や複数タブ（ACP_PROBE は添字 1 の
/// 空スレへ送信・ACTIVITY_PROBE は状態一覧）を前提にする。通常起動では種付けしない（新プロジェクトが
/// デモ 3 タブで始まる混乱を断つ・2026-08-17）。単独でモックが欲しい時は NECODER_DEMO_THREADS=1。
fn demo_threads_requested() -> bool {
    [
        "NECODER_DEMO_THREADS",
        "NECODER_ACP_PROBE",
        "NECODER_ACTIVITY_PROBE",
        "NECODER_HEREDOC_PROBE",
    ]
    .iter()
    .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

fn seed_threads() -> Vec<Thread> {
    let rope = Thread {
        id: new_thread_id(),
        persisted_entries: 0,
        touched_files: Vec::new(),
        plan: Vec::new(),
        name_is_custom: false,
        commands: Vec::new(),
        goal: None,
        goal_actions: Vec::new(),
        name: "rope設計".into(),
        color: thread_color(0),
        running: false,
        done: None,
        done_at: None,
        persisted_unseen: None,
        turn_started_at: None,
        // 種スレッドにも実感のある時刻を（offscreen 検証で「開始/入力」表示が写る）。
        created_at_ms: now_unix_ms() - 2 * 60 * 60 * 1000,
        last_input_at_ms: Some(now_unix_ms() - 5 * 60 * 1000),
        last_prompt: Some("rope の設計を Zed のやり方と比べて詰めて".into()),
        model: "fable".into(),
        permission_mode: "default".into(),
        effort: "high".into(),
        agent: "Claude Code".into(),
        context: Vec::new(),
        draft: String::new(),
        tokens_used: 23_400,
        tokens_max: 200_000,
        tokens_shown: 23_400.0,
        command_tx: None,
        available_modes: Vec::new(),
        current_mode_id: SharedString::default(),
        configs: Vec::new(),
        options: BTreeMap::new(),
        options_in_flight: HashSet::new(),
        pending_permission: None,
        pending_elicitation: None,
        // 遷移スナップショット（P1）の種: offscreen 検証で herd 行/セル帯に digest が写る。
        digest: Some("結論: MVP は ropey。Buffer trait で後から差し替え可能に。".into()),
        muted: false,
        tier2: None,
        queued_prompts: Vec::new(),
        steerable: false,
        steering: None,
        acp_session_id: None,
        session_lost: false,
        startup_exit: None,
        session_note: None,
        session_serial: 0,
        session_used: false,
        auth_required: false,
        auth_choices: Vec::new(),
        auth_login: None,
        auth_detail: None,
        auth_resend: false,
        chat: None,
        session_resumable: false,
        last_active_at_ms: 0,
        background: Default::default(),
        own_runs: Default::default(),
        usage: usage::CostMeter::default(),
        usage_key: None,
        stock_key: None,
        replay_pending: false,
        handoff_preamble: None,
        fork: None,
        seat: None,
        session_seated: false,
        seat_tools: HashMap::new(),
        entries: vec![
            Entry::User("MVPのバッファ、ropey と Zed の sum-tree どっちに寄せるべき？".into()),
            Entry::Thinking(
                "Zed の text crate は sum-tree ベースで CRDT 前提の設計。協調編集を MVP で切るなら過剰。\
                 ropey は API が安定していて docs も厚い。undo 履歴は rope と独立に持てるので移行コストも低い…"
                    .into(),
            ),
            Entry::Step {
                id: None,
                tool: "Read".into(),
                args: "(zed/crates/text/src/text.rs)".into(),
                result: Some("1,842 行 — SumTree<Chunk> / anchor / clock::Global を確認".into()),
                result_lines: 1,
                diffs: Vec::new(),
                parent: None,
            },
            Entry::Step {
                id: None,
                tool: "Update Todos".into(),
                args: "".into(),
                result: Some("☒ text crate の設計を調査\n☐ Buffer trait の切り方を決める".into()),
                result_lines: 2,
                diffs: Vec::new(),
                parent: None,
            },
            Entry::Agent(
                r#"## 結論: MVP は **ropey**

Zed の `text` crate は CRDT（協調編集）前提の **sum-tree** で、単独編集の MVP には複雑さが釣り合いません。

- `ropey` は API が安定・docs も厚い
- undo 履歴を rope と独立に持てる → 移行コストが低い
- `Buffer` を trait で切れば後から差し替え可能

```rust
pub trait Buffer {
    fn insert(&mut self, offset: usize, text: &str);
}
```

後で sum-tree 系へ寄せる道も残せます。"#
                    .into(),
            ),
        ],
    };
    vec![
        rope,
        Thread::empty("tab色分け", 1),
        Thread::empty("gpui起動", 2),
    ]
}

impl AgentPanel {
    /// この Step が書いたファイルのうち、necoder がその場でプレビューできる物（最初の 1 つ）。
    /// 実在は 1 パス 1 回だけ確かめて控える（ターン終了で捨てる）＝描画のたびに stat しない。
    fn step_preview_path(&self, diffs: &[PermissionDiff]) -> Option<PathBuf> {
        diffs.iter().find_map(|diff| {
            let path = Path::new(&diff.path);
            if !path.is_absolute() || !chat_core::folder::is_previewable(path) {
                return None;
            }
            let exists = *self
                .preview_exists
                .borrow_mut()
                .entry(diff.path.clone())
                .or_insert_with(|| self.dest_host.is_remote() || path.is_file());
            // remote は手元から stat できないので出しておく（開く側が扱いを決める）。
            (exists && !self.dest_host.is_remote()).then(|| path.to_path_buf())
        })
    }

    fn render_preview_chip(
        &self,
        entry_index: usize,
        path: PathBuf,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hover_background = theme.bg3;
        let hover_text = theme.fg0;
        div().flex().pt(px(2.)).child(
            div()
                .id(("step-preview", entry_index))
                .flex()
                .items_center()
                .gap(px(5.))
                .px(px(8.))
                .py(px(2.))
                .rounded(px(5.))
                .border_1()
                .border_color(theme.border)
                .text_size(px(11.))
                .text_color(theme.fg1)
                .cursor_pointer()
                .hover(move |style| style.bg(hover_background).text_color(hover_text))
                .child("▣")
                .child(SharedString::from(i18n::t!("chat.preview")))
                .tooltip(ui::Tooltip::text(
                    SharedString::from(i18n::t!("chat.preview_tip")),
                    theme.clone(),
                ))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |_panel, _, _window, cx| {
                        // transcript のドラッグ選択と、ルートの「composer へフォーカスを戻す」に流さない。
                        cx.stop_propagation();
                        cx.emit(PanelEvent::OpenPreviewRequest { path: path.clone() });
                    }),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Claude Code が `@` 参照を**ファイルとして読む**綴り（2026-09-30 に同梱の claude を API へ繋がずに
    /// 走らせて実測: `@a b/メモ 1.txt` は何も添付されず、`@"a b/メモ 1.txt"` は中身が添付された）。
    #[test]
    fn mention_tokens_quote_what_claude_code_would_cut_short() {
        assert_eq!(mention_token("src/main.rs"), "@src/main.rs");
        assert_eq!(mention_token("docs/FLEET-V2.md"), "@docs/FLEET-V2.md");
        // 空白で切れる（実際に届いていなかった形: `@docs/病院AI機能` までしか読まれない）。
        assert_eq!(
            mention_token("docs/病院AI機能 場面整理 (3).pdf"),
            "@\"docs/病院AI機能 場面整理 (3).pdf\""
        );
        // 英数字で終わらないパスは末尾の `\b` で手前へ縮む（`docs/メモ` → `docs`）。
        assert_eq!(mention_token("docs/メモ"), "@\"docs/メモ\"");
        assert_eq!(mention_token("crates/"), "@\"crates/\"");
        // `"` を含むと囲めない。そのまま渡す（エージェントが本文のパスを見て自分で読む）。
        assert_eq!(mention_token("a \"b\".txt"), "@a \"b\".txt");
    }

    /// `@` の後ろを打っている間だけ候補を出す。メールアドレス・書き終えた参照・語の途中では出さない。
    #[test]
    fn mention_word_is_read_only_while_typing_after_an_at_sign() {
        let at_end = |text: &str| mention_query_at(text, "");
        assert_eq!(at_end("@"), Some((0, String::new())));
        assert_eq!(
            at_end("見て @fle"),
            Some(("見て ".len(), "fle".to_string()))
        );
        // 日本語の直後でも開く（確定時に空白を挟む）。
        assert_eq!(at_end("この@src"), Some(("この".len(), "src".to_string())));
        // 日本語入力のままの全角も読む。
        assert_eq!(at_end("＠ｆｌｅ"), Some((0, "fle".to_string())));
        // メールアドレス・空白を含む語・確定済み（末尾に空白）は開かない。
        assert_eq!(at_end("mail me at foo@example.com"), None);
        assert_eq!(at_end("@src main"), None);
        assert_eq!(at_end("@src/main.rs "), None);
        // 書き終えた語の途中へキャレットを戻しただけでは開かない。
        assert_eq!(mention_query_at("@src", "/main.rs"), None);
        // 語の直後が空白なら、途中の行でも開く。
        assert_eq!(
            mention_query_at("@doc", " 続き"),
            Some((0, "doc".to_string()))
        );
    }

    /// 確定は `@語` を `@パス ` に置き換える。日本語の直後なら空白を挟む（Claude Code は `@` の直前が
    /// 行頭・空白・`。、？！` の時だけ参照として読む）。
    #[test]
    fn accepted_mention_is_separated_so_claude_code_reads_it() {
        assert_eq!(mention_insertion(None, "src/main.rs"), "@src/main.rs ");
        assert_eq!(mention_insertion(Some(' '), "src/main.rs"), "@src/main.rs ");
        assert_eq!(
            mention_insertion(Some('。'), "src/main.rs"),
            "@src/main.rs "
        );
        assert_eq!(
            mention_insertion(Some('の'), "src/main.rs"),
            " @src/main.rs "
        );
        assert_eq!(mention_insertion(Some('の'), "a b.txt"), " @\"a b.txt\" ");
    }

    /// 候補の並び: 語をそのまま含むパスが先・同じ扱いなら短いパスが先。＋context と `@` は同じ並びで、
    /// ＋context の Enter はこの先頭を添付する（以前は並べる前の順で探していて、見えている先頭と違った）。
    #[test]
    fn file_candidates_put_contiguous_and_short_paths_first() {
        let files: Vec<SharedString> = vec![
            "crates/workspace/src/workspace/fleet_view.rs".into(),
            "docs/FLEET-V2.md".into(),
            "crates/foo/lib_extra.rs".into(),
        ];
        assert_eq!(
            file_candidates(&files, "fle", 8),
            vec![
                SharedString::from("docs/FLEET-V2.md"),
                SharedString::from("crates/workspace/src/workspace/fleet_view.rs"),
                // 散在一致（f…l…e）は後ろ。
                SharedString::from("crates/foo/lib_extra.rs"),
            ]
        );
        assert_eq!(file_candidates(&files, "fle", 1).len(), 1);
        assert!(file_candidates(&files, "zzz", 8).is_empty());
    }

    #[test]
    fn a_chip_shows_a_short_readable_name() {
        // プロジェクトの中は相対パスのまま（どこのファイルかが分かる）。
        assert_eq!(context_chip_label("src/main.rs"), "src/main.rs");
        // 外のファイルはファイル名だけ（全体はツールチップ）。**どちらの OS で走っても**
        // 両方の流儀の絶対パスを絶対として扱う（実行中 OS の規則で判定しない）。
        assert_eq!(context_chip_label("/Users/me/work/notes.md"), "notes.md");
        assert_eq!(context_chip_label(r"C:\Users\me\work\notes.md"), "notes.md");
        assert_eq!(context_chip_label(r"\\\\server\share\notes.md"), "notes.md");
        assert!(looks_absolute("/x") && looks_absolute(r"C:\x") && looks_absolute("D:/x"));
        assert!(!looks_absolute("src/main.rs") && !looks_absolute("x:y"));
        // 貼り付けた画像は機械が付けた名前なので呼び名に置き換える。
        assert_eq!(
            context_chip_label("/var/cache/necoder/chat-paste/paste-123-4.png"),
            i18n::translate("agent.pasted_image").as_str()
        );
    }

    /// Design Mode の要素は composer の本文に足していくだけで、送らない（人が確かめて送る）。
    /// 複数の要素を足しても 1 通の下書きにまとまる。
    #[gpui::test]
    fn design_elements_are_appended_to_the_composer_without_sending(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "design_append");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            panel
                .composer
                .update(cx, |composer, cx| composer.set_plain_text("このボタンを直して", cx));
            panel.append_to_composer("### 画面の要素: button#start\n- ページ: http://localhost:5173/", cx);
            panel.append_to_composer("### 画面の要素: h1\n", cx);
            assert_eq!(
                panel.composer_text(cx),
                "このボタンを直して\n\n### 画面の要素: button#start\n- ページ: http://localhost:5173/\n\n### 画面の要素: h1"
            );
            let thread = &panel.threads[panel.active];
            assert!(thread.entries.is_empty(), "送信していない");
            assert!(!thread.running);
        });
        if let Err(error) = std::fs::remove_file(settings_path) {
            eprintln!("一時設定を消せない: {error}");
        }
    }

    /// composer の本文を丸ごと差し替えたら（下書きの復元・Design の要素）、次の描画で全部の行が出る。
    /// 差し替え前も後も buffer の version は 0 から始まるので、折り返し表を作り直さないと 1 行目しか出ない。
    #[gpui::test]
    fn replaced_composer_text_shows_every_line(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "composer_lines");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        cx.run_until_parked();
        let one_line = panel.read_with(cx, |panel, cx| panel.composer.read(cx).content_height());
        panel.update(cx, |panel, cx| panel.append_to_composer("一\n二\n三", cx));
        cx.run_until_parked();
        let three_lines = panel.read_with(cx, |panel, cx| panel.composer.read(cx).content_height());
        assert!(
            f32::from(three_lines) >= f32::from(one_line) * 2.5,
            "3 行が出ていない: {three_lines:?}（1 行 = {one_line:?}）"
        );
        if let Err(error) = std::fs::remove_file(settings_path) {
            eprintln!("一時設定を消せない: {error}");
        }
    }

    /// Design Mode の切り抜きは画像の添付になり、チップには要素の呼び名が出る。外したら名前も消える。
    #[gpui::test]
    fn labeled_images_show_their_label_on_the_chip(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "design_chip");
        let directory = std::env::temp_dir().join(format!(
            "necoder_design_chip_{}_{}",
            std::process::id(),
            now_unix_ms()
        ));
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let path = panel
                .attach_image_in(
                    &editor_view::PastedImage {
                        format: gpui::ImageFormat::Png,
                        bytes: vec![1, 2, 3],
                    },
                    &directory,
                    cx,
                )
                .expect("添付になる");
            panel
                .context_labels
                .insert(path.clone(), SharedString::from("◎ button#start"));
            let thread = &panel.threads[panel.active];
            assert_eq!(thread.context, vec![path.clone()]);
            assert_eq!(std::fs::read(path.as_ref()).ok(), Some(vec![1, 2, 3]));
            panel.remove_context(0, cx);
            assert!(
                !panel.context_labels.contains_key(&path),
                "外したら名前も消える"
            );
        });
        if let Err(error) = std::fs::remove_dir_all(&directory) {
            eprintln!("一時フォルダを消せない: {error}");
        }
        if let Err(error) = std::fs::remove_file(settings_path) {
            eprintln!("一時設定を消せない: {error}");
        }
    }

    /// 復元した会話でも「頼んだこと」は**最後の**人間の発話（FLEET-V2 §3.2-3 / P1 残の回収）。
    /// 途中のアシスタント発言やツール行に引っぱられない。
    #[test]
    fn last_prompt_comes_from_the_latest_user_turn() {
        assert_eq!(last_prompt_from_entries(&[]), None);
        let entries = vec![
            Entry::User("rope を設計して".into()),
            Entry::Agent("やりました".into()),
            Entry::User("テストも足して".into()),
            Entry::Agent("足しました".into()),
        ];
        assert_eq!(
            last_prompt_from_entries(&entries).as_deref(),
            Some("テストも足して")
        );
    }

    /// 短い入力は畳まない（数行の指示に「▸ 全 N 行」が付くと邪魔なだけ）。
    #[test]
    fn short_input_is_not_foldable() {
        assert!(!user_entry_foldable("直して"));
        assert!(!user_entry_foldable(
            &"行\n".repeat(USER_COLLAPSE_MIN_LINES)
        ));
    }

    /// 行数が閾値を超えたら畳む対象。
    #[test]
    fn many_lines_are_foldable() {
        let text = "行\n".repeat(USER_COLLAPSE_MIN_LINES + 1);
        assert!(user_entry_foldable(&text));
    }

    /// 改行の無い長文の貼り付けも畳む（折り返しで何十行にもなるため）。
    #[test]
    fn one_long_line_is_foldable() {
        let text = "a".repeat(USER_COLLAPSE_MIN_BYTES + 1);
        assert!(user_entry_foldable(&text));
    }

    /// プレビューは先頭 [`USER_PREVIEW_LINES`] 行 + `…`（何を送ったかは残す）。
    #[test]
    fn preview_keeps_the_head_and_marks_the_rest() {
        let text = (1..=30)
            .map(|n| format!("行{n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let preview = user_entry_preview(&text);
        assert!(preview.starts_with("行1\n行2"), "先頭から見せる: {preview}");
        assert_eq!(
            preview.lines().count(),
            USER_PREVIEW_LINES,
            "行数は閾値どおり: {preview}"
        );
        assert!(preview.ends_with('…'), "続きがあると分かる: {preview}");
        assert!(!preview.contains("行9"), "9 行目以降は出さない: {preview}");
    }

    /// 改行の無い長文は文字数で切る（行数だけ見ていると 1 行のまま巨大になる）。
    #[test]
    fn preview_clips_a_single_long_line_by_chars() {
        let text = "b".repeat(USER_COLLAPSE_MIN_BYTES * 2);
        let preview = user_entry_preview(&text);
        assert_eq!(
            preview.chars().count(),
            USER_PREVIEW_CHARS + 1,
            "… の 1 文字ぶん"
        );
    }

    fn tones(diff: &[(DiffTone, String)]) -> String {
        diff.iter()
            .map(|(tone, text)| {
                let mark = match tone {
                    DiffTone::Context => " ",
                    DiffTone::Removed => "-",
                    DiffTone::Added => "+",
                };
                format!("{mark}{text}")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn snap_highlights_never_splits_multibyte_chars() {
        // クラッシュ再現: 全角 '（'(bytes 8..11) の内側 byte 9 を跨ぐ run。gpui の layout_line は
        // この run を `split_at(9)` して abort する。サニタイズ後は全端点が文字境界に乗ること。
        let text = " TextRun（=フォントラン）のまま）";
        let style = HighlightStyle::default();
        let dirty = vec![
            (0..9, style),              // '（' の途中で終わる（mid-char）
            (9..text.len() + 5, style), // mid-char 始まり + 範囲外終わり
            (3..3, style),              // 空（捨てる）
        ];
        let snapped = snap_highlights_to_char_boundaries(text, dirty);
        for (range, _) in &snapped {
            assert!(
                text.is_char_boundary(range.start) && text.is_char_boundary(range.end),
                "run {range:?} が文字境界に乗らない",
            );
            assert!(range.start < range.end, "空 run が残っている");
            assert!(range.end <= text.len(), "範囲外");
        }
        // 先頭 run は '（' の手前（byte 8）へ縮む。
        assert_eq!(snapped[0].0, 0..8);
    }

    #[test]
    fn streaming_overlapping_markdown_spans_stay_within_text() {
        // 再発クラッシュ: ストリーミング中の nested markdown（`***太字***` は Strong と Emphasis を
        // 同一レンジで二重に、`**`code`**` は Strong が Code を内包）は run が重なり、snap だけでは
        // 合計 run 長が本文を超えて gpui の layout_line が split_at で abort する。描画前に
        // combine→snap を通せば、run は非重複・昇順・文字境界に乗り、合計 ≤ 本文長に収まること。
        let text = "太字コード";
        let style = HighlightStyle {
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        };
        // `***太字コード***` 相当: Strong と Emphasis が全域で重なる（合計 2×本文長）。
        let overlapping = vec![(0..text.len(), style), (0..text.len(), style)];
        let combined =
            gpui::combine_highlights(overlapping, std::iter::empty()).collect::<Vec<_>>();
        let runs = snap_highlights_to_char_boundaries(text, combined);

        let mut covered = 0usize;
        let mut prev_end = 0usize;
        for (range, _) in &runs {
            assert!(
                text.is_char_boundary(range.start) && text.is_char_boundary(range.end),
                "run {range:?} が文字境界に乗らない",
            );
            assert!(range.start < range.end, "空 run");
            assert!(range.end <= text.len(), "範囲外 run {range:?}");
            assert!(range.start >= prev_end, "run が重なっている {range:?}");
            prev_end = range.end;
            covered += range.len();
        }
        assert!(
            covered <= text.len(),
            "run 合計 {covered} が本文長 {} を超過（layout_line が abort する）",
            text.len(),
        );
    }

    #[test]
    fn word_range_in_selects_word_cjk_and_underscore() {
        // 英単語: 途中でも語直後の境界でも同じ語（editor_core::word_range_at と同じ規律）。
        assert_eq!(word_range_in("hello world", 2), (0, 5));
        assert_eq!(word_range_in("hello world", 5), (0, 5)); // 直後の境界は手前の語
        assert_eq!(word_range_in("hello world", 8), (6, 11));
        // アンダースコアは語に含む（識別子を 1 語で選ぶ）。
        assert_eq!(word_range_in("foo_bar", 3), (0, 7));
        // CJK は連続する塊を 1 語として選ぶ。
        assert_eq!(word_range_in("認証API", 0), (0, "認証API".len()));
        // 記号/空白の上では選択なし（空範囲）。
        assert_eq!(word_range_in("a - b", 2), (2, 2));
        // offset は末尾へクランプ（範囲外でも panic しない）。
        assert_eq!(word_range_in("hi", 99), (0, 2));
    }

    #[test]
    fn digest_tail_takes_last_sentences() {
        // 最終段落の末尾 2 文だけを 1 行に畳む（P1 素材②）。
        let text = "## 結論\n\n途中の説明。これは長い前置き。最後の判断はこう。次はテストを書く。";
        assert_eq!(
            digest_tail(text).unwrap().as_ref(),
            "最後の判断はこう。 次はテストを書く。"
        );
        // 英文はピリオド+空白で区切る（`src/main.rs` のようなパス内の `.` では切らない）。
        let english = "Refactored src/main.rs cleanly. All tests pass now.";
        assert_eq!(digest_tail(english).unwrap().as_ref(), english);
        // 空・空白のみは None。
        assert_eq!(digest_tail("  \n "), None);
        // 長文は末尾 140 字へ … 付きで畳む。改行は空白 1 つへ。
        let long = format!("{}。おわり", "あ".repeat(200));
        let digest = digest_tail(&long).unwrap();
        assert!(digest.starts_with('…'));
        assert!(digest.chars().count() <= 141);
        assert!(!digest_tail("一行目\nまだ続く").unwrap().contains('\n'));
    }

    /// 上部に固定する「いまの問い」は既定で必ず 1 行。改行を含む長い入力で帯が伸びて
    /// 回答を画面外へ押し出していた（2026-09-11 報告）ので、畳んだ側の高さを保証する。
    #[test]
    fn pinned_prompt_folds_to_one_line_and_expands_on_request() {
        let prompt = "ACP の固定帯を直したい\n\n- 長いと縮める\n- クリックで展開";
        let (folded, foldable) = pinned_prompt_body(prompt, false);
        assert!(foldable, "畳めるので ▸ を出す");
        assert!(!folded.contains('\n'), "畳んだ側は必ず 1 行");
        assert_eq!(folded.as_ref(), "ACP の固定帯を直したい …");

        let (full, _) = pinned_prompt_body(prompt, true);
        assert_eq!(full.as_ref(), prompt, "展開したら全文");

        // 短い 1 行の問いは畳んでも変わらない＝操作を生やさない。
        let (body, foldable) = pinned_prompt_body("直して", false);
        assert!(!foldable);
        assert_eq!(body.as_ref(), "直して");
    }

    #[test]
    fn flatten_digest_line_folds_multiline_tool_titles() {
        // 複数行のシェルコマンドは先頭行 + … に畳む（稼働中ラインが縦に伸びない保証）。
        assert_eq!(
            flatten_digest_line("cargo build \\\n  --release \\\n  -p necoder").as_ref(),
            "cargo build \\ …"
        );
        // 1 行でも 100 字を超えたら … 付きで切り詰める（生成中行は truncate が無く折り返すため）。
        let long = "x".repeat(200);
        let flat = flatten_digest_line(&long);
        assert_eq!(flat.chars().count(), 100 + " …".chars().count());
        // 短い 1 行はそのまま。前後の空白は落とす。
        assert_eq!(flatten_digest_line("  Bash(ls)  ").as_ref(), "Bash(ls)");
    }

    #[test]
    fn claude_cat_heredoc_is_compacted_into_a_file_write_step() {
        let title = r#"cd /Users/daichi/Work/experience/new-vc; cat > src/tinyvc/data/acoustic_dataset.py <<'PYEOF'
"""Stage B dataset."""

import torch
PYEOF"#;
        assert_eq!(
            compact_shell_heredoc(title),
            Some(CompactHeredoc::Write {
                path: "src/tinyvc/data/acoustic_dataset.py".to_string(),
                append: false,
                content: "\"\"\"Stage B dataset.\"\"\"\n\nimport torch".to_string(),
            })
        );
    }

    #[test]
    fn wrapped_claude_heredoc_is_compacted_but_other_commands_are_not() {
        let title = "Bash(cat >> 'notes.txt' <<EOF\nnext\nEOF)";
        assert_eq!(
            compact_shell_heredoc(title),
            Some(CompactHeredoc::Write {
                path: "notes.txt".to_string(),
                append: true,
                content: "next".to_string(),
            })
        );
        assert_eq!(compact_shell_heredoc("cat README.md"), None);
        // 終端の無い `<<` は heredoc ではない（`grep "a<<b"` のような誤検出を畳まない）。
        assert_eq!(compact_shell_heredoc("python3 - <<'PY'\nprint(1)"), None);
    }

    /// 標準入力へ script を流し込む実行（`python3 - <<'PY'`）は、**見出しにコマンドだけ**を残して
    /// 本文を展開領域へ回す。畳まないと script 全文が transcript を占領する（2026-09-11 報告）。
    #[test]
    fn stdin_script_heredoc_keeps_the_command_and_folds_the_body() {
        assert_eq!(
            compact_shell_heredoc("python3 - <<'PY'\nimport pathlib\nprint(1)\nPY"),
            Some(CompactHeredoc::Script {
                command: "python3 -".to_string(),
                content: "import pathlib\nprint(1)".to_string(),
            })
        );
    }

    /// heredoc の後ろに続くコマンドは見出しに残す（畳んで消さない）。`cat >` もこの場合は
    /// 「書き込み」見出しにすると後続を取りこぼすので、コマンドを見せる側へ倒す。
    #[test]
    fn commands_after_the_heredoc_stay_visible_in_the_label() {
        assert_eq!(
            compact_shell_heredoc("python3 - <<'PY'\nprint(1)\nPY\ncargo test -p agent_panel"),
            Some(CompactHeredoc::Script {
                command: "python3 -\ncargo test -p agent_panel".to_string(),
                content: "print(1)".to_string(),
            })
        );
        assert_eq!(
            compact_shell_heredoc("cat > a.txt <<EOF\nx\nEOF\nls"),
            Some(CompactHeredoc::Script {
                command: "cat > a.txt\nls".to_string(),
                content: "x".to_string(),
            })
        );
    }

    #[test]
    fn diff_trims_common_prefix_and_suffix() {
        // 中央 1 行だけの変更 → 周辺は context、中央だけ -/+。
        let old = "a\nb\nc\nd\ne";
        let new = "a\nb\nX\nd\ne";
        let result = tones(&compact_line_diff(Some(old), new));
        assert_eq!(result, " a\n b\n-c\n+X\n d\n e");
    }

    #[test]
    fn diff_new_file_is_all_added() {
        let result = compact_line_diff(None, "l1\nl2");
        assert_eq!(result.len(), 2);
        assert!(result
            .iter()
            .all(|(tone, _)| matches!(tone, DiffTone::Added)));
    }

    #[test]
    fn diff_caps_large_blocks_with_summary() {
        // 30 行の追加 → 14 行 + 「他 N 行」の要約 1 行（文言はロケール依存なので数字で見る）。
        let new: String = (0..30).map(|i| format!("line{i}\n")).collect();
        let result = compact_line_diff(Some(""), &new);
        assert_eq!(result.len(), 15); // 14 + 要約
        let summary = &result.last().unwrap().1;
        assert!(summary.contains("16"), "要約行に残り行数が入る: {summary}");
        assert!(
            !summary.starts_with("line"),
            "要約行は本文でない: {summary}"
        );
    }

    /// 短い出力はそのまま。行数も素直に返す。
    #[test]
    fn short_tool_output_is_left_alone() {
        let (text, lines) = cap_output("ok\ndone\n");
        assert_eq!(text, "ok\ndone");
        assert_eq!(lines, 2);
    }

    /// 長い出力は**両端**を残す。`Read` の頭も `cargo build` の尻も落とさないため。
    #[test]
    fn long_tool_output_keeps_both_ends() {
        let source: String = (0..1000).map(|i| format!("line{i}\n")).collect();
        let (text, lines) = cap_output(&source);
        assert_eq!(lines, 1000, "丸める前の行数をそのまま返す");
        assert!(text.contains("line0"), "先頭が残る: {}", &text[..40]);
        assert!(text.contains("line999"), "末尾が残る");
        assert!(!text.contains("line500"), "中間は畳まれる");
        assert!(
            text.lines().count() < 250,
            "載せる本文は両端ぶんに収まる: {}",
            text.lines().count()
        );
    }

    /// **畳んだ要約は丸める前の大きさを出す**（2026-09-05 のユーザー指摘「いい感じに畳まれてない」）。
    /// 以前は末尾 24 行に丸めてから数えていたので、1000 行の出力が「24 行」に見えていた。
    #[test]
    fn collapsed_summary_reports_the_original_size() {
        let source: String = (0..1000).map(|i| format!("line{i}\n")).collect();
        let (text, lines) = cap_output(&source);
        let summary = step_result_summary(&text, lines.max(text.lines().count()));
        assert!(summary.contains("1000"), "要約に元の行数が出る: {summary}");
    }

    #[test]
    fn human_tokens_formats_thousands() {
        assert_eq!(human_tokens(999), "999");
        assert_eq!(human_tokens(23_400), "23.4k");
        assert_eq!(human_tokens(200_000), "200k");
    }

    #[test]
    fn human_elapsed_adds_hours_and_minutes() {
        assert_eq!(human_elapsed(45), "45s");
        assert_eq!(human_elapsed(60), "1m 0s");
        assert_eq!(human_elapsed(83), "1m 23s");
        assert_eq!(human_elapsed(3600), "1h 0m 0s");
        assert_eq!(human_elapsed(3723), "1h 2m 3s");
    }

    #[test]
    fn closed_transcript_releases_entries_and_restores_full_tool_output() {
        let mut thread = Thread::empty("退避", 0);
        thread.entries = vec![
            Entry::User("依頼".into()),
            Entry::Step {
                id: Some("call-1".into()),
                tool: "Edit".into(),
                args: "引数".into(),
                result: Some("結果".repeat(100_000).into()),
                result_lines: 100_000,
                diffs: vec![PermissionDiff {
                    path: "a.rs".into(),
                    old_text: Some("前".into()),
                    new_text: "後".into(),
                }],
                parent: None,
            },
        ];
        let expected = serde_json::to_value(&thread.entries).unwrap();
        let mut closed = ClosedThread::new(thread);
        assert!(closed.thread.entries.is_empty());
        assert_eq!(closed.thread.entries.capacity(), 0);
        let path = closed.transcript.as_ref().unwrap().to_path_buf();
        assert!(path.exists());
        closed.restore_entries().unwrap();
        assert_eq!(
            serde_json::to_value(&closed.thread.entries).unwrap(),
            expected
        );
        assert_eq!(closed.thread.last_prompt.as_deref(), Some("依頼"));
        assert!(!path.exists());
    }

    #[test]
    fn failed_transcript_restore_keeps_retry_state() {
        let mut thread = Thread::empty("退避", 0);
        thread.entries.push(Entry::Agent("本文".into()));
        let mut closed = ClosedThread::new(thread);
        let path = closed.transcript.as_ref().unwrap().to_path_buf();
        let contents = std::fs::read(&path).unwrap();
        std::fs::write(&path, "broken").unwrap();
        assert!(closed.restore_entries().is_err());
        assert!(closed.transcript.is_some());
        std::fs::write(&path, contents).unwrap();
        closed.restore_entries().unwrap();
        assert!(matches!(&closed.thread.entries[0], Entry::Agent(text) if text.as_ref() == "本文"));
    }

    #[test]
    fn streaming_markdown_cache_bounds_source_bytes() {
        let mut cache = MarkdownBlockCache::default();
        let mut text = "a".repeat(32 * 1024);
        for _ in 0..100 {
            text.push('b');
            cache.parse(&text);
            assert!(
                cache.order.iter().map(|key| key.len).sum::<usize>()
                    <= TRANSCRIPT_CACHE_SOURCE_BYTES
            );
        }
        assert!(cache.blocks.len() < MarkdownBlockCache::CAPACITY);
        let count = cache.blocks.len();
        let oversized = "x".repeat(TRANSCRIPT_CACHE_SOURCE_BYTES + 1);
        assert!(!cache.parse(&oversized).is_empty());
        assert_eq!(cache.blocks.len(), count);
    }

    #[test]
    fn tool_location_infers_language_with_line_and_quotes() {
        assert_eq!(
            infer_language_from_tool_argument("src/main.rs:42:7"),
            Some(lang::LanguageId::Rust)
        );
        assert_eq!(
            infer_language_from_tool_argument("Read (config/app.yaml)"),
            Some(lang::LanguageId::Yaml)
        );
        assert_eq!(infer_language_from_tool_argument("cargo test"), None);
    }

    #[test]
    fn acp_syntax_cache_reuses_and_bounds_entries() {
        let mut cache = SyntaxHighlightCache::default();
        let source = "fn main() { let value = 1; }";
        let first = cache.highlight(lang::LanguageId::Rust, source);
        let second = cache.highlight(lang::LanguageId::Rust, source);
        assert!(!first.is_empty());
        assert_eq!(first, second);
        assert_eq!(cache.highlighters.len(), 1);
        assert_eq!(cache.spans.len(), 1);

        let markdown = cache.highlight(
            lang::LanguageId::Markdown,
            "# Title\n\nA **strong** value.\n",
        );
        assert!(markdown
            .iter()
            .any(|span| span.kind == lang::HighlightKind::Heading));

        for index in 0..(SyntaxHighlightCache::CAPACITY + 8) {
            cache.highlight(
                lang::LanguageId::Rust,
                &format!("fn generated_{index}() {{}}"),
            );
        }
        assert!(cache.spans.len() <= SyntaxHighlightCache::CAPACITY);
    }

    #[test]
    fn markdown_block_cache_reuses_and_bounds_entries() {
        let mut cache = MarkdownBlockCache::default();
        let source = "# Result\n\nA **cached** paragraph.\n";
        let first = cache.parse(source);
        let second = cache.parse(source);
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(cache.blocks.len(), 1);

        for index in 0..(MarkdownBlockCache::CAPACITY + 8) {
            cache.parse(&format!("## Generated {index}\n"));
        }
        assert!(cache.blocks.len() <= MarkdownBlockCache::CAPACITY);
    }

    #[test]
    fn previous_user_entry_follows_prompt_boundaries() {
        let entries = vec![
            Entry::User("first".into()),
            Entry::Agent("answer".into()),
            Entry::User("second".into()),
            Entry::Agent("long answer".into()),
        ];

        assert_eq!(previous_user_entry_index(&entries, 4), Some(2));
        assert_eq!(previous_user_entry_index(&entries, 2), Some(0));
        assert_eq!(previous_user_entry_index(&entries, 0), None);
        assert_eq!(previous_user_entry_index(&entries, usize::MAX), Some(2));
    }

    /// 固定プロンプトは、ビューポート先頭にかかる回答を求めた指示を出す。帯を消すのは会話の先頭に
    /// 戻ったときだけで、発話が先頭を通っても帯は残る（上へ遡るほど、その位置の古い指示へ切り替わる）。
    #[test]
    fn pinned_prompt_follows_the_answer_at_the_viewport_top() {
        let entries = vec![
            Entry::User("first".into()),
            Entry::Agent("answer".into()),
            Entry::User("second".into()),
            Entry::Agent("long answer".into()),
        ];

        let at = |item_ix: usize, offset: f32| ListOffset {
            item_ix,
            offset_in_item: px(offset),
        };

        assert_eq!(pinned_user_entry_index(&entries, at(3, 40.)), Some(2));
        assert_eq!(pinned_user_entry_index(&entries, at(2, 10.)), Some(2));
        assert_eq!(pinned_user_entry_index(&entries, at(2, 0.)), Some(0));
        assert_eq!(pinned_user_entry_index(&entries, at(1, 0.)), Some(0));
        assert_eq!(pinned_user_entry_index(&entries, at(0, 10.)), Some(0));
        assert_eq!(pinned_user_entry_index(&entries, at(0, 0.)), None);
        assert_eq!(pinned_user_entry_index(&entries, at(4, 0.)), Some(2));
    }

    /// message rail（O17）: 発話が 3 つ以上ある時だけ、発話ごとに印。位置はエントリの並びで割り、
    /// いま読んでいる指示（先頭にかかる直前の発話）だけ current。
    #[test]
    fn message_rail_marks_each_prompt() {
        let short = vec![
            Entry::User("a".into()),
            Entry::Agent("b".into()),
            Entry::User("c".into()),
        ];
        assert!(
            message_rail_marks(&short, 0).is_empty(),
            "発話 2 つでは出さない"
        );
        let entries = vec![
            Entry::User("first".into()),
            Entry::Agent("answer".into()),
            Entry::User("second".into()),
            Entry::Agent("long answer".into()),
            Entry::User("third".into()),
        ];
        let marks = message_rail_marks(&entries, 3);
        assert_eq!(
            marks.iter().map(|mark| mark.entry).collect::<Vec<_>>(),
            vec![0, 2, 4]
        );
        assert_eq!(
            marks.iter().map(|mark| mark.position).collect::<Vec<_>>(),
            vec![0.0, 0.5, 1.0]
        );
        assert_eq!(
            marks.iter().map(|mark| mark.current).collect::<Vec<_>>(),
            vec![false, true, false],
            "先頭が 2 番目の回答にかかっている＝2 番目の指示を読んでいる"
        );
    }

    #[gpui::test]
    fn the_message_rail_appears_with_enough_prompts(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "message-rail");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            panel.threads[active].entries = vec![
                Entry::User("a".into()),
                Entry::Agent("b".into()),
                Entry::User("c".into()),
            ];
            assert!(panel.render_message_rail(cx).is_none());
            panel.threads[active].entries.push(Entry::User("d".into()));
            assert!(panel.render_message_rail(cx).is_some());
        });
        let _ = std::fs::remove_file(settings_path);
    }

    #[gpui::test]
    fn rename_dialog_trims_name_and_ignores_empty_input(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "rename_dialog");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let index = panel.active;
            let original = panel.threads[index].name.clone();
            let theme = panel.theme.clone();
            let color = panel.threads[index].color;
            let editor = cx.new(|cx| {
                let mut editor = EditorView::plain(theme, color, true, cx);
                editor.set_plain_text("  新しいスレッド名  ", cx);
                editor
            });
            panel.renaming = Some((index, editor));
            assert!(panel.render_rename_dialog(cx).is_some());
            panel.confirm_rename(cx);
            assert_eq!(panel.threads[index].name.as_ref(), "新しいスレッド名");
            assert!(panel.threads[index].name_is_custom);

            let theme = panel.theme.clone();
            let editor = cx.new(|cx| {
                let mut editor = EditorView::plain(theme, color, true, cx);
                editor.set_plain_text("   \n  ", cx);
                editor
            });
            panel.renaming = Some((index, editor));
            panel.confirm_rename(cx);
            assert_eq!(
                panel.threads[index].name.as_ref(),
                "新しいスレッド名",
                "空入力では直前の名前を維持する（元名: {original})"
            );
        });
        let _ = std::fs::remove_file(settings_path);
    }

    #[gpui::test]
    fn transcript_focus_dispatches_copy_to_panel(cx: &mut gpui::TestAppContext) {
        let settings_path = std::env::temp_dir().join(format!(
            "necoder_agent_copy_{}_{}.json",
            std::process::id(),
            now_unix_ms()
        ));
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).unwrap();
        cx.update(|cx| settings::init(Some(settings_path.clone()), None, cx));

        // 通常起動の transcript は空（デモ種の廃止・2026-08-17）なので、コピー対象の本文は
        // テストが自前で積む（初回描画前に入れれば transcript_regions に載る）。
        let (panel, cx) = cx.add_window_view(|_window, cx| {
            let mut panel = AgentPanel::new(Theme::dark(), cx);
            if let Some(thread) = panel.threads.get_mut(panel.active) {
                thread.entries.push(Entry::Agent("コピー検証の本文".into()));
            }
            panel
        });
        let expected = panel.update(cx, |panel, _cx| {
            let regions = panel.transcript_regions.borrow();
            let first = regions.first().expect("transcript に選択可能な本文がある");
            let text = first.text.to_string();
            panel.transcript_selection = Some(TranscriptSelection {
                start: TranscriptPoint {
                    region: first.id,
                    offset: 0,
                },
                end: TranscriptPoint {
                    region: first.id,
                    offset: first.text.len(),
                },
                selecting: false,
            });
            text
        });
        let focus = panel.read_with(cx, |panel, _cx| panel.transcript_focus.clone());
        cx.update(|window, cx| {
            focus.focus(window, cx);
            focus.dispatch_action(&editor_view::Copy, window, cx);
        });

        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some(expected)
        );
        let _ = std::fs::remove_file(settings_path);
    }

    /// 回帰: **生成中**の末尾本文も過去本文と同じ選択可能パス（push_selectable）に載り、
    /// ドラッグ選択 → ⌘C でコピーできる（旧: 生成中は別ビュー StreamingTextView で選択不可・
    /// 2026-08-26 一本化）。長文（>256 文字）にして reveal を即全開示させ、タイプライタ時計の
    /// 非決定性を避ける（新ストリームは 256 文字超なら打ち直さず全表示・reduce/非アクティブでも全表示）。
    #[gpui::test]
    fn live_streaming_text_is_selectable(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "live_select");
        let live_text = "あ".repeat(300); // 単一段落・300 文字（>256 で即全開示）
        let (panel, cx) = cx.add_window_view(|_window, cx| {
            let mut panel = AgentPanel::new(Theme::dark(), cx);
            if let Some(thread) = panel.threads.get_mut(panel.active) {
                thread.running = true; // 生成中を模擬
                thread.entries.push(Entry::Agent(live_text.clone().into()));
            }
            panel
        });
        let copied = panel.update(cx, |panel, _cx| {
            assert!(panel.live_reveal >= 300, "長い新ストリームは即全開示される");
            let regions = panel.transcript_regions.borrow();
            let live = regions
                .last()
                .expect("生成中の本文が選択可能リージョンに載る");
            assert_eq!(
                live.text.as_ref(),
                live_text,
                "生成中の本文が丸ごと 1 リージョンとして選択可能"
            );
            let end = live.text.len();
            let live_region = live.id;
            let first_region = regions
                .iter()
                .map(|region| region.id)
                .min()
                .expect("リージョンが 1 つ以上ある");
            drop(regions);
            panel.transcript_selection = Some(TranscriptSelection {
                start: TranscriptPoint {
                    region: first_region,
                    offset: 0,
                },
                end: TranscriptPoint {
                    region: live_region,
                    offset: end,
                },
                selecting: false,
            });
            panel.transcript_selected_text()
        });
        assert!(
            copied.is_some_and(|text| text.contains(&live_text)),
            "生成中の本文が選択テキストに含まれる（= ⌘C でコピーできる）"
        );
        let _ = std::fs::remove_file(settings_path);
    }

    /// スクロールで可視項目の順序が変わっても本文の Entity を使い回す。
    /// 同じ項目を計測・描画で複数回組む場合は独立した TextLayout が必要。
    #[gpui::test]
    fn transcript_text_cache_survives_visible_range_changes(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "scroll_text_cache");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        cx.run_until_parked();
        panel.update(cx, |panel, cx| {
            let frame = |panel: &mut AgentPanel, items: &[usize], cx: &mut Context<AgentPanel>| {
                // 実際の描画と同じ経路でフレーム内の登録を初期化する。
                let _transcript = panel.render_transcript(cx);
                for &item in items {
                    panel
                        .transcript_region_cursor
                        .set(RegionId { item, sub: 0 });
                    let text = if item == 11 || item == 12 {
                        "同じ本文 日本語".into()
                    } else {
                        format!("本文 {item} 日本語").into()
                    };
                    let _element = panel.selectable_text(text, cx);
                }
                panel
                    .transcript_regions
                    .borrow()
                    .iter()
                    .map(|region| region.styled.clone())
                    .collect::<Vec<_>>()
            };
            let first = frame(panel, &[10, 11, 11, 12], cx);
            assert_ne!(
                first[0].entity_id(),
                first[1].entity_id(),
                "別の項目は別のレイアウト"
            );
            assert_ne!(
                first[1].entity_id(),
                first[2].entity_id(),
                "同一フレームの重複計測も分離"
            );
            let scrolled = frame(panel, &[11, 11, 12, 13], cx);
            assert_eq!(
                first[1].entity_id(),
                scrolled[0].entity_id(),
                "可視範囲が動いても再利用"
            );
            assert_eq!(first[2].entity_id(), scrolled[1].entity_id());
            assert_eq!(first[3].entity_id(), scrolled[2].entity_id());
            let reversed = frame(panel, &[12, 11, 11, 10], cx);
            assert_eq!(
                first[0].entity_id(),
                reversed[3].entity_id(),
                "末尾追従の逆順でも再利用"
            );
            assert_eq!(first[1].entity_id(), reversed[1].entity_id());
            assert_eq!(first[2].entity_id(), reversed[2].entity_id());
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// ホイールイベントを実際に配送し、List だけの通知で表示位置が更新されることを確かめる。
    #[gpui::test]
    fn transcript_wheel_scroll_updates_view_and_reuses_text(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "scroll_reuse_wheel");
        let (panel, cx) = cx.add_window_view(|_window, cx| {
            let mut panel = AgentPanel::new(Theme::dark(), cx);
            let active = panel.active;
            panel.threads[active].entries = (0..12)
                .map(|index| {
                    Entry::Agent(
                        format!("本文 {index} 日本語の段落です。\n\n二段落目 {index} です。")
                            .into(),
                    )
                })
                .collect();
            panel.reset_transcript_list(true);
            panel
        });
        cx.simulate_resize(gpui::size(px(600.), px(800.)));
        cx.run_until_parked();
        let (position, before, entities) = panel.update(cx, |panel, _cx| {
            let entities: HashSet<_> = panel
                .transcript_regions
                .borrow()
                .iter()
                .map(|region| region.styled.entity_id())
                .collect();
            (
                panel.transcript_list.viewport_bounds().center(),
                panel.transcript_list.logical_scroll_top(),
                entities,
            )
        });
        cx.simulate_event(gpui::ScrollWheelEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(120.))),
            ..Default::default()
        });
        cx.run_until_parked();
        panel.update(cx, |panel, cx| {
            let after = panel.transcript_list.logical_scroll_top();
            assert!(
                after.item_ix < before.item_ix
                    || (after.item_ix == before.item_ix
                        && after.offset_in_item < before.offset_in_item),
                "ホイールで過去の本文へ動く"
            );
            assert!(
                panel.render_jump_to_latest(cx).is_some(),
                "最新へボタンも更新する"
            );
            let regions = panel.transcript_regions.borrow();
            assert!(
                regions.iter().any(|region| region.bounds.get().is_some()
                    && entities.contains(&region.styled.entity_id())),
                "表示中の本文 Entity を再利用する"
            );
            // スクロール後の表示位置から文字を拾える（古い TextLayout の座標を使わない）。
            let region = regions
                .iter()
                .find(|region| region.bounds.get().is_some())
                .unwrap();
            let point = region.bounds.get().unwrap().center();
            let expected = region.id;
            drop(regions);
            assert_eq!(
                panel.transcript_point_at(point, cx).unwrap().region,
                expected
            );
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// 回帰: transcript のクリックは、`list` が**高さを測るためだけに描いた**リージョンを踏んでも
    /// 落ちない（v0.1.15 のクラッシュ・2026-09-11）。`list` は可視範囲だけを描き、可視外のエントリは
    /// 計測のために描いて捨てる（= 画面上の位置を持たない）。しかも末尾追従中は下から上へ描くので、
    /// 「登録順 = 画面順」を前提にしていた旧ヒットテストは ①位置を持たないリージョンの bounds を
    /// 掴んで panic ②画面のどこを押しても最下エントリの先頭が返る、の 2 つを踏んでいた。
    #[gpui::test]
    fn transcript_hit_test_skips_unpainted_regions(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "transcript_hit");
        let (panel, cx) = cx.add_window_view(|_window, cx| {
            let mut panel = AgentPanel::new(Theme::dark(), cx);
            if let Some(thread) = panel.threads.get_mut(panel.active) {
                for index in 0..40 {
                    thread
                        .entries
                        .push(Entry::Agent(format!("本文 {index} 行目").into()));
                }
            }
            panel
        });
        cx.run_until_parked();
        panel.update(cx, |panel, cx| {
            {
                let regions = panel.transcript_regions.borrow();
                let painted = regions
                    .iter()
                    .filter(|region| region.bounds.get().is_some())
                    .count();
                assert!(
                    painted > 0 && painted < regions.len(),
                    "積まれた {} のうち描かれたのは可視ぶんだけ（実際 {painted}）",
                    regions.len()
                );
            }
            // 画面のどこを押しても落ちない（旧実装は最下リージョンより下で panic した）。
            let points: Vec<TranscriptPoint> = [0., 80., 300., 700., 2000.]
                .into_iter()
                .map(|y| {
                    panel
                        .transcript_point_at(gpui::point(px(100.), px(y)), cx)
                        .expect("描かれたリージョンがあるので点が返る")
                })
                .collect();
            // 下を押すほど後ろの点 = 登録順ではなく画面順で走査している。
            assert!(
                points.windows(2).all(|pair| pair[0] <= pair[1]),
                "画面順に並んでいない: {points:?}"
            );
            assert!(
                points[0].region < points[points.len() - 1].region,
                "上端と下端が同じリージョンへ丸められている: {points:?}"
            );
            // コピーも画面順（上 → 下）で連結される（登録順のままだと逆さに繋がる）。
            let regions = panel.transcript_regions.borrow();
            let first = regions.iter().map(|region| region.id).min().unwrap();
            let last = regions.iter().map(|region| region.id).max().unwrap();
            let last_len = regions
                .iter()
                .find(|region| region.id == last)
                .map(|region| region.text.len())
                .unwrap();
            drop(regions);
            panel.transcript_selection = Some(TranscriptSelection {
                start: TranscriptPoint {
                    region: first,
                    offset: 0,
                },
                end: TranscriptPoint {
                    region: last,
                    offset: last_len,
                },
                selecting: false,
            });
            let copied = panel.transcript_selected_text().expect("全選択のコピー");
            let zero = copied.find("本文 0 行目").expect("先頭エントリが含まれる");
            let one = copied.find("本文 1 行目").expect("次のエントリが含まれる");
            assert!(zero < one, "画面順に連結されていない:\n{copied}");
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// 生成中（running）の submit はキューへ積み、即送信しない（User entry を増やさない）。
    /// 取消でキューが空になる。ターン完了時の自動フラッシュは session を要するのでここでは検証しない。
    #[gpui::test]
    fn submit_queues_prompt_while_running(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "queue");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            panel.threads[active].running = true; // 生成中を模擬
            let entries_before = panel.threads[active].entries.len();
            panel
                .composer
                .update(cx, |composer, cx| composer.set_plain_text("次の指示", cx));
            panel.submit(cx);
            let thread = &panel.threads[active];
            assert_eq!(thread.queued_prompts, vec!["次の指示".to_string()]);
            assert_eq!(thread.entries.len(), entries_before, "即送信していない");
            assert!(thread.running, "running のまま");
            panel.remove_queued_prompt(0, cx);
            assert!(panel.threads[active].queued_prompts.is_empty());
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// 外から指定のスレッドへ人間の発話として送る（変更レビューの注記）。表示中のタブを奪わず、
    /// transcript には User として残る。生成中なら送信待ちに積み、そのスレッドのターン完了で
    /// （裏のタブのままでも）流れる。
    #[gpui::test]
    fn send_user_prompt_to_reaches_a_background_thread_without_switching(
        cx: &mut gpui::TestAppContext,
    ) {
        let settings_path = std::env::temp_dir().join(format!(
            "necoder_agent_send_to_{}_{}.json",
            std::process::id(),
            now_unix_ms()
        ));
        std::fs::write(
            &settings_path,
            r#"{"onboarded":true,"agent_prewarm":false}"#,
        )
        .unwrap();
        cx.update(|cx| settings::init(Some(settings_path.clone()), None, cx));
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let shown = panel.active;
            let target = panel.new_thread_index(cx);
            panel.switch_thread(shown, cx);
            assert_ne!(shown, target);
            let (command_tx, mut command_rx) = mpsc::unbounded::<SessionCommand>();
            panel.threads[target].command_tx = Some(command_tx);
            panel.dest_cwd = Some(std::env::temp_dir());

            assert!(panel.send_user_prompt_to(target, "レビューコメント（1 件）".into(), cx));
            assert_eq!(panel.active, shown, "表示中のタブを奪わない");
            assert!(matches!(
                panel.threads[target].entries.last(),
                Some(Entry::User(text)) if text.as_ref() == "レビューコメント（1 件）"
            ));
            match command_rx.try_recv() {
                Ok(SessionCommand::Prompt(text)) => assert_eq!(text, "レビューコメント（1 件）"),
                other => panic!("prompt が送られていない: {other:?}"),
            }

            // 生成中は送信待ちへ。ターン完了で、裏のタブのまま流れる。
            assert!(panel.threads[target].running);
            assert!(panel.send_user_prompt_to(target, "2 通目".into(), cx));
            assert_eq!(
                panel.threads[target].queued_prompts,
                vec!["2 通目".to_string()]
            );
            panel.on_event(
                target,
                AgentEvent::TurnEnded {
                    reason: TurnEnd::Completed,
                },
                cx,
            );
            assert!(panel.threads[target].queued_prompts.is_empty());
            match command_rx.try_recv() {
                Ok(SessionCommand::Prompt(text)) => assert_eq!(text, "2 通目"),
                other => panic!("送信待ちが流れていない: {other:?}"),
            }
            assert_eq!(panel.active, shown);
            assert!(
                !panel.send_user_prompt_to(99, "x".into(), cx),
                "無いスレッドは false"
            );
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// 送信待ちの「今すぐ」のテスト用: 生成中のアクティブスレッドに手で送信路を付け、送信待ちを積む。
    /// ターンの終わりで本物のエージェント（自動命名・要約・先張り）を起こさない設定で開く。
    fn running_thread_with_queue<'a>(
        cx: &'a mut gpui::TestAppContext,
        label: &str,
        steerable: bool,
        queue: &[&str],
    ) -> (
        Entity<AgentPanel>,
        &'a mut gpui::VisualTestContext,
        mpsc::UnboundedReceiver<SessionCommand>,
        PathBuf,
    ) {
        let settings_path = std::env::temp_dir().join(format!(
            "necoder_agent_{label}_{}_{}.json",
            std::process::id(),
            now_unix_ms()
        ));
        std::fs::write(
            &settings_path,
            r#"{"onboarded":true,"agent_prewarm":false,"agent_auto_name":false,"tier2_summaries":false}"#,
        )
        .expect("テスト用の設定を書ける");
        cx.update(|cx| settings::init(Some(settings_path.clone()), None, cx));
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let (command_tx, command_rx) = mpsc::unbounded::<SessionCommand>();
        panel.update(cx, |panel, _cx| {
            let active = panel.active;
            panel.dest_cwd = Some(std::env::temp_dir());
            let thread = &mut panel.threads[active];
            thread.command_tx = Some(command_tx);
            thread.running = true;
            thread.steerable = steerable;
            thread.queued_prompts = queue.iter().map(|prompt| prompt.to_string()).collect();
        });
        (panel, cx, command_rx, settings_path)
    }

    fn last_user_text(panel: &AgentPanel) -> Option<String> {
        panel.threads[panel.active]
            .entries
            .iter()
            .rev()
            .find_map(|entry| match entry {
                Entry::User(text) => Some(text.to_string()),
                _ => None,
            })
    }

    /// 差し込める相手（`steerable`）の「今すぐ」: ターンを止めずに `Steer` を送る（`Cancel` は出さない）。
    /// 受け取られる（`Injected`）までは transcript に出さず、カードの先頭で待つ。受け取られたら
    /// **その時点の transcript の末尾**に人の発話として入り、ターンは走ったまま。残りの送信待ちは
    /// ターンの終わりで流れる。待っている間の「今すぐ」は押せない。
    #[gpui::test]
    fn queued_now_steers_into_the_running_turn_when_advertised(cx: &mut gpui::TestAppContext) {
        let (panel, cx, mut command_rx, settings_path) =
            running_thread_with_queue(cx, "steer_now", true, &["次はテスト", "README も直して"]);
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            panel.on_event(active, AgentEvent::AgentChunk("作業中の本文".into()), cx);
            let entries_before = panel.threads[active].entries.len();
            panel.send_queued_now(1, cx);
            let id = match command_rx.try_recv() {
                Ok(SessionCommand::Steer { id, text, images }) => {
                    assert_eq!(text, "README も直して");
                    assert!(images.is_empty());
                    id
                }
                other => panic!("Steer を期待: {other:?}"),
            };
            assert!(command_rx.try_recv().is_err(), "Cancel は出さない");
            let thread = &panel.threads[active];
            assert_eq!(thread.queued_prompts, vec!["次はテスト".to_string()]);
            assert_eq!(
                thread.steering.as_ref().map(|steer| steer.prompt.as_str()),
                Some("README も直して")
            );
            assert_eq!(thread.entries.len(), entries_before, "受け取られるまで出さない");
            assert!(thread.running);

            // 待っている間は 1 本ずつ（押しても何も送らない）。
            panel.send_queued_now(0, cx);
            assert!(command_rx.try_recv().is_err(), "2 本目は送らない");

            panel.on_event(
                active,
                AgentEvent::Steered {
                    id,
                    outcome: SteerOutcome::Injected,
                },
                cx,
            );
            let thread = &panel.threads[active];
            assert!(thread.steering.is_none());
            assert!(thread.running, "同じターンの続き");
            assert!(
                matches!(thread.entries.last(), Some(Entry::User(text)) if text.as_ref() == "README も直して"),
                "transcript の末尾に人の発話として入る"
            );
            assert_eq!(
                thread.last_prompt.as_ref().map(|prompt| prompt.as_ref()),
                Some("README も直して")
            );
            // 差し込みの後の本文は、差し込みの下の新しい本文になる。
            panel.on_event(active, AgentEvent::AgentChunk("了解".into()), cx);
            assert!(matches!(
                panel.threads[active].entries.last(),
                Some(Entry::Agent(text)) if text.as_ref() == "了解"
            ));
            assert!(command_rx.try_recv().is_err());

            panel.on_event(
                active,
                AgentEvent::TurnEnded {
                    reason: TurnEnd::Completed,
                },
                cx,
            );
            match command_rx.try_recv() {
                Ok(SessionCommand::Prompt(text)) => assert_eq!(text, "次はテスト"),
                other => panic!("残りの送信待ちが流れていない: {other:?}"),
            }
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// 差し込みを広告しない相手の「今すぐ」は今までどおり: 行を先頭へ寄せて中断し、閉じたら送る。
    /// slash コマンドの行は差し込める相手でも中断して送る（ターンの頭でしか効かない）。
    #[gpui::test]
    fn queued_now_interrupts_then_resends_without_the_advertisement(cx: &mut gpui::TestAppContext) {
        for (steerable, prompt) in [(false, "README も直して"), (true, "/compact")] {
            let (panel, cx, mut command_rx, settings_path) =
                running_thread_with_queue(cx, "interrupt_now", steerable, &["次はテスト", prompt]);
            panel.update(cx, |panel, cx| {
                let active = panel.active;
                panel.send_queued_now(1, cx);
                assert!(
                    matches!(command_rx.try_recv(), Ok(SessionCommand::Cancel)),
                    "中断する（steerable={steerable}）"
                );
                assert_eq!(
                    panel.threads[active].queued_prompts,
                    vec![prompt.to_string(), "次はテスト".to_string()],
                    "押した行が先頭"
                );
                assert!(panel.threads[active].steering.is_none());
                panel.on_event(
                    active,
                    AgentEvent::TurnEnded {
                        reason: TurnEnd::Interrupted,
                    },
                    cx,
                );
                match command_rx.try_recv() {
                    Ok(SessionCommand::Prompt(text)) => assert_eq!(text, prompt),
                    other => panic!("中断の後に送り直していない: {other:?}"),
                }
                assert_eq!(last_user_text(panel).as_deref(), Some(prompt));
            });
            let _ = std::fs::remove_file(settings_path);
        }
    }

    /// ターンの閉じ際に着いた差し込み（`TurnOver`）: 応答を待つ間はターンの終わりでも送信待ちを流さず、
    /// 応答で行を先頭へ戻して次のターンとして送る（後ろの行より先に）。セッションを立て直したら、
    /// 待っていた差し込みは送信待ちへ戻り、前のセッションの残響（古い id）は捨てる。
    #[gpui::test]
    fn a_steer_that_missed_the_turn_is_sent_first_next_turn(cx: &mut gpui::TestAppContext) {
        let (panel, cx, mut command_rx, settings_path) =
            running_thread_with_queue(cx, "steer_late", true, &["次はテスト", "README も直して"]);
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            panel.send_queued_now(1, cx);
            let Ok(SessionCommand::Steer { id, .. }) = command_rx.try_recv() else {
                panic!("Steer を期待");
            };
            panel.on_event(
                active,
                AgentEvent::TurnEnded {
                    reason: TurnEnd::Completed,
                },
                cx,
            );
            assert!(command_rx.try_recv().is_err(), "応答を待つ間は流さない");
            panel.on_event(
                active,
                AgentEvent::Steered {
                    id,
                    outcome: SteerOutcome::TurnOver,
                },
                cx,
            );
            match command_rx.try_recv() {
                Ok(SessionCommand::Prompt(text)) => assert_eq!(text, "README も直して"),
                other => panic!("差し込めなかった行が先に送られていない: {other:?}"),
            }
            assert_eq!(
                panel.threads[active].queued_prompts,
                vec!["次はテスト".to_string()]
            );
            assert_eq!(last_user_text(panel).as_deref(), Some("README も直して"));

            // 立て直し: 待っていた差し込みは送信待ちの先頭へ戻り、古い id の結果は何もしない。
            panel.send_queued_now(0, cx);
            let Ok(SessionCommand::Steer { id: stale, .. }) = command_rx.try_recv() else {
                panic!("Steer を期待");
            };
            panel.on_event(
                active,
                AgentEvent::SessionStarted {
                    session_id: "next".into(),
                    resumed: true,
                    resumable: true,
                    steerable: true,
                },
                cx,
            );
            assert!(panel.threads[active].steering.is_none());
            assert_eq!(
                panel.threads[active].queued_prompts,
                vec!["次はテスト".to_string()]
            );
            let entries = panel.threads[active].entries.len();
            panel.on_event(
                active,
                AgentEvent::Steered {
                    id: stale,
                    outcome: SteerOutcome::Injected,
                },
                cx,
            );
            assert_eq!(panel.threads[active].entries.len(), entries, "残響は捨てる");
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// 差し込みが拒まれた（`Refused`）: 理由を 1 行出し、行を先頭へ戻して「中断 → 送り直し」に落ちる。
    #[gpui::test]
    fn a_refused_steer_falls_back_to_interrupt_and_resend(cx: &mut gpui::TestAppContext) {
        let (panel, cx, mut command_rx, settings_path) =
            running_thread_with_queue(cx, "steer_refused", true, &["README も直して"]);
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            panel.send_queued_now(0, cx);
            let Ok(SessionCommand::Steer { id, .. }) = command_rx.try_recv() else {
                panic!("Steer を期待");
            };
            panel.on_event(
                active,
                AgentEvent::Steered {
                    id,
                    outcome: SteerOutcome::Refused("model rejected images".into()),
                },
                cx,
            );
            assert!(matches!(command_rx.try_recv(), Ok(SessionCommand::Cancel)));
            assert!(matches!(
                panel.threads[active].entries.last(),
                Some(Entry::Agent(text)) if text.contains("model rejected images")
            ));
            assert_eq!(
                panel.threads[active].queued_prompts,
                vec!["README も直して".to_string()]
            );
            panel.on_event(
                active,
                AgentEvent::TurnEnded {
                    reason: TurnEnd::Interrupted,
                },
                cx,
            );
            match command_rx.try_recv() {
                Ok(SessionCommand::Prompt(text)) => assert_eq!(text, "README も直して"),
                other => panic!("送り直していない: {other:?}"),
            }
        });
        let _ = std::fs::remove_file(settings_path);
    }
    /// ＋context を開くと絞り込み欄がキーを受け、Esc で閉じて composer へフォーカスが戻る（#39）。
    #[gpui::test]
    fn context_menu_takes_keys_and_returns_focus(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "context_focus");
        let (panel, cx) = cx.add_window_view(|_window, cx| {
            let mut panel = AgentPanel::new(Theme::dark(), cx);
            panel.context_files = vec!["src/main.rs".into(), "README.md".into()];
            panel
        });
        cx.update(|window, cx| {
            panel.update(cx, |panel, cx| panel.toggle_context_menu(window, cx));
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let panel = panel.read(cx);
            let focus = panel.context_focus.as_ref().expect("開いている");
            assert!(focus.is_focused(window), "絞り込み欄にフォーカスがある");
        });
        cx.simulate_keystrokes("r e a");
        panel.read_with(cx, |panel, _cx| assert_eq!(panel.context_query, "rea"));
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| {
            let panel = panel.read(cx);
            assert!(!panel.context_menu_open);
            assert!(panel.context_focus.is_none());
            assert!(
                panel.composer.read(cx).focus_handle(cx).is_focused(window),
                "composer へ戻る"
            );
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// ＋context の候補の上でホイールを回すと、候補の中だけが動き背面の transcript は動かない。
    #[gpui::test]
    fn context_menu_scroll_does_not_reach_transcript(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "context_scroll");
        let (panel, cx) = cx.add_window_view(|_window, cx| {
            let mut panel = AgentPanel::new(Theme::dark(), cx);
            panel.context_files = (0..40)
                .map(|index| SharedString::from(format!("src/file_{index:02}.rs")))
                .collect();
            let active = panel.active;
            panel.threads[active].entries = (0..200)
                .map(|index| Entry::Agent(format!("応答 {index}").into()))
                .collect();
            panel
        });
        cx.update(|window, cx| {
            panel.update(cx, |panel, cx| panel.toggle_context_menu(window, cx));
        });
        cx.run_until_parked();
        let scroll_at =
            |cx: &mut gpui::VisualTestContext, position: gpui::Point<Pixels>, delta_y: f32| {
                cx.simulate_event(gpui::ScrollWheelEvent {
                    position,
                    delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(delta_y))),
                    ..Default::default()
                });
                cx.run_until_parked();
            };
        let transcript_top = |cx: &mut gpui::VisualTestContext| {
            panel.read_with(cx, |panel, _cx| {
                let top = panel.transcript_list.logical_scroll_top();
                (top.item_ix, top.offset_in_item)
            })
        };
        let menu = cx
            .debug_bounds("context-menu")
            .expect("＋context が描かれている");
        let first_row = cx.debug_bounds("context-file-0").expect("先頭の候補");

        // 背面に届けば transcript は動く（この位置で動くことを先に確かめる）。
        let before = transcript_top(cx);
        scroll_at(
            cx,
            gpui::point(menu.right() + px(40.), menu.top() - px(100.)),
            300.,
        );
        let moved = transcript_top(cx);
        assert_ne!(before, moved, "transcript の上ならホイールで動く");

        // 候補の上で上下どちらに回しても transcript は動かない。
        scroll_at(cx, menu.center(), -300.);
        scroll_at(cx, menu.center(), 120.);
        assert_eq!(transcript_top(cx), moved, "背面へホイールが抜けない");

        // 候補の中身はスクロールする（下へ回すと先頭の行が上へずれる）。
        scroll_at(cx, menu.center(), -300.);
        let scrolled_row = cx.debug_bounds("context-file-0");
        assert!(
            scrolled_row.is_none_or(|row| row.top() < first_row.top()),
            "候補の中だけがスクロールする"
        );
        let _ = std::fs::remove_file(settings_path);
    }

    /// スレッドの context（Captain の役割・現況表）は普通の発話には前置するが、slash コマンドには
    /// 付けない。前置すると先頭が `/` でなくなり、`/clear` がただの文としてエージェントに届く。
    #[gpui::test]
    fn prompt_context_is_not_prepended_to_slash_commands(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "prompt_context_slash");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            let (command_tx, mut command_rx) = mpsc::unbounded::<SessionCommand>();
            panel.threads[active].command_tx = Some(command_tx);
            panel.dest_cwd = Some(std::env::temp_dir());
            panel.set_prompt_context(active, "ROLE\n".to_string());
            let mut sent = |panel: &mut AgentPanel, prompt: &str, cx: &mut Context<AgentPanel>| {
                panel.send_prompt_text(prompt.to_string(), cx);
                panel.threads[active].running = false;
                match command_rx.try_recv() {
                    Ok(SessionCommand::Prompt(text)) => text,
                    other => panic!("prompt が送られていない: {other:?}"),
                }
            };
            assert_eq!(
                sent(panel, "目標", cx),
                "<necoder-context>\nROLE\n</necoder-context>\n\n目標"
            );
            assert_eq!(sent(panel, "/clear", cx), "/clear");
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// 認証切れ（OAuth 失効）の Failed は一般のエラーと区別する: 再ログインカードを立てるが、
    /// **セッションは残す**（adapter が次の prompt で resume する）。セッション終了の Failed だけが
    /// 送信路を捨てる。再接続は直近の指示を送り直す（宛先未確定なので err_no_project で畳まれるが、
    /// User entry が積まれカードが消えることを確認する）。
    #[gpui::test]
    fn auth_failure_raises_relogin_card_and_reconnect_resends(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "auth_card");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            let (command_tx, _command_rx) = mpsc::unbounded::<SessionCommand>();
            panel.threads[active].command_tx = Some(command_tx);
            panel.threads[active]
                .entries
                .push(Entry::User("続きをやって".into()));

            // 一般のエラー（ストリーミング切断）はカードを立てず、セッションも残す。
            panel.threads[active].running = true;
            panel.on_event(
                active,
                AgentEvent::Failed(
                    "Internal error: API Error: Connection closed mid-response".into(),
                ),
                cx,
            );
            assert!(!panel.threads[active].auth_required);
            assert!(panel.threads[active].command_tx.is_some());

            // 認証切れはカードを立て、プロセス（送信路）を捨てる。
            panel.threads[active].running = true;
            panel.on_event(
                active,
                AgentEvent::Failed(
                    "Internal error: Failed to authenticate: OAuth session expired and could not \
                     be refreshed: {\"errorKind\":\"authentication_failed\"}"
                        .into(),
                ),
                cx,
            );
            let thread = &panel.threads[active];
            assert!(thread.auth_required, "再ログインカードを立てる");
            assert!(
                thread.command_tx.is_some(),
                "セッションは残す（adapter が次の prompt で resume する）"
            );
            assert!(!thread.running);

            // resume にも失敗して「session has ended」が返ったら、送信路を捨てて次で新プロセス。
            panel.threads[active].running = true;
            panel.on_event(
                active,
                AgentEvent::Failed(
                    "Internal error: The Claude Agent session has ended. Please start a new session."
                        .into(),
                ),
                cx,
            );
            assert!(
                panel.threads[active].command_tx.is_none(),
                "終了したセッションの送信路は捨てる"
            );

            panel.reconnect_after_auth(cx);
            let thread = &panel.threads[active];
            assert!(!thread.auth_required, "再接続でカードは消える");
            let resent = thread
                .entries
                .iter()
                .filter(
                    |entry| matches!(entry, Entry::User(text) if text.as_ref() == "続きをやって"),
                )
                .count();
            assert_eq!(resent, 2, "直近の指示を送り直す");
        });
        let _ = std::fs::remove_file(settings_path);
    }

    fn auth_choices_for_test() -> Vec<acp_client::AuthChoice> {
        vec![
            acp_client::AuthChoice {
                id: "oauth".into(),
                name: "Log in with Google".into(),
            },
            acp_client::AuthChoice {
                id: "api-key".into(),
                name: "API key".into(),
            },
        ]
    }

    /// ACP のログイン: 方式を受けるとカードを立て、失敗の行は出さず、生成中を畳む。方式を押すと
    /// `authenticate` を頼み、通ったら最後の発話を**重ねずに**送り直す。
    #[gpui::test]
    fn auth_required_offers_methods_and_resends_once_after_login(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "auth_methods");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            let (command_tx, mut command_rx) = mpsc::unbounded::<SessionCommand>();
            panel.threads[active].command_tx = Some(command_tx);
            panel.threads[active]
                .entries
                .push(Entry::User("やあ".into()));
            panel.threads[active].running = true;

            panel.on_event(
                active,
                AgentEvent::AuthRequired {
                    choices: auth_choices_for_test(),
                    detail: None,
                },
                cx,
            );
            let thread = &panel.threads[active];
            assert!(thread.auth_required);
            assert!(!thread.running, "ログイン待ちは生成中にしない");
            assert_eq!(thread.auth_choices.len(), 2);
            assert_eq!(thread.entries.len(), 1, "失敗の行を足さない");

            panel.start_auth_login(auth_choices_for_test()[0].clone(), cx);
            assert!(matches!(
                command_rx.try_recv(),
                Ok(SessionCommand::Authenticate(id)) if id == "oauth"
            ));
            let login = panel.threads[active].auth_login.clone().expect("進行中");
            assert_eq!(login.method, "Log in with Google");

            panel.on_event(
                active,
                AgentEvent::AuthLoginUrl("https://accounts.example/auth".into()),
                cx,
            );
            let login = panel.threads[active].auth_login.clone().expect("進行中");
            assert_eq!(login.url.as_deref(), Some("https://accounts.example/auth"));

            // 捨てた prompt の知らせ（理由なし）では進行中のログインを消さない。
            panel.on_event(
                active,
                AgentEvent::AuthRequired {
                    choices: auth_choices_for_test(),
                    detail: None,
                },
                cx,
            );
            assert!(panel.threads[active].auth_login.is_some());

            // 通らなかった理由はカードに出て、方式を選び直せる。
            panel.on_event(
                active,
                AgentEvent::AuthRequired {
                    choices: auth_choices_for_test(),
                    detail: Some("API key is not set".into()),
                },
                cx,
            );
            let thread = &panel.threads[active];
            assert!(thread.auth_login.is_none());
            assert_eq!(thread.auth_detail.as_deref(), Some("API key is not set"));

            panel.on_event(active, AgentEvent::AuthLoginCompleted, cx);
            let thread = &panel.threads[active];
            assert!(!thread.auth_required, "通ったらカードを消す");
            assert!(thread.auth_choices.is_empty());
            assert!(thread.auth_detail.is_none());
            let users = thread
                .entries
                .iter()
                .filter(|entry| matches!(entry, Entry::User(text) if text.as_ref() == "やあ"))
                .count();
            assert_eq!(users, 1, "返事の無い発話は重ねない");
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// 発話を送っていないセッション（先張り・復元）がログインで断られても、通った時に古い発話を
    /// 送り直さない。裏のスレッドでも未確認の印を付けない。
    #[gpui::test]
    fn login_without_a_refused_prompt_resends_nothing(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "auth_prewarm");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            let (command_tx, _command_rx) = mpsc::unbounded::<SessionCommand>();
            let thread = &mut panel.threads[active];
            thread.command_tx = Some(command_tx);
            thread.entries.push(Entry::User("前の発話".into()));
            thread.entries.push(Entry::Agent("前の返事".into()));
            let before = thread.entries.len();
            thread.running = false;
            thread.done = None;

            panel.on_event(
                active,
                AgentEvent::AuthRequired {
                    choices: auth_choices_for_test(),
                    detail: None,
                },
                cx,
            );
            assert!(panel.threads[active].auth_required, "方式は見せる");
            panel.on_event(active, AgentEvent::AuthLoginCompleted, cx);
            let thread = &panel.threads[active];
            assert!(!thread.auth_required);
            assert_eq!(thread.entries.len(), before, "古い発話を送り直さない");
            assert!(!thread.running);
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// ログイン中の「やめる」はプロセスごと止める（ブラウザを待ち続けない）。ログイン前に閉じるだけなら
    /// セッションは残す。
    #[gpui::test]
    fn cancelling_a_login_drops_the_session(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "auth_cancel");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            let (command_tx, _command_rx) = mpsc::unbounded::<SessionCommand>();
            panel.threads[active].command_tx = Some(command_tx);
            panel.on_event(
                active,
                AgentEvent::AuthRequired {
                    choices: auth_choices_for_test(),
                    detail: None,
                },
                cx,
            );
            panel.dismiss_auth_card(cx);
            assert!(!panel.threads[active].auth_required);
            assert!(panel.threads[active].command_tx.is_some(), "閉じるだけ");

            panel.start_auth_login(auth_choices_for_test()[0].clone(), cx);
            panel.dismiss_auth_card(cx);
            assert!(panel.threads[active].auth_login.is_none());
            assert!(panel.threads[active].command_tx.is_none(), "やめたら止める");
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// bypass permissions 選択中に届いた許可リクエストは UI 側で即 Allow を返す
    /// （エージェント側の set_mode 反映レースの窓を塞ぐ）。Blocked には積まない。
    #[gpui::test]
    fn permission_request_auto_allows_in_bypass_mode(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "bypass_auto");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let (respond_tx, mut respond_rx) = mpsc::unbounded::<usize>();
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            panel.threads[active].permission_mode = "bypassPermissions".into();
            panel.on_event(
                active,
                AgentEvent::PermissionRequest {
                    title: "Bash: cargo test".into(),
                    kind: None,
                    paths: Vec::new(),
                    diffs: Vec::new(), // diff 無し＝スナップショット不要の同期応答経路
                    raw_input: None,
                    options: vec![
                        PermissionChoice {
                            label: "拒否".into(),
                            kind: PermissionKind::Reject,
                        },
                        PermissionChoice {
                            label: "許可".into(),
                            kind: PermissionKind::Allow,
                        },
                    ],
                    tool_call_id: String::new(),
                    mcp_tool: false,
                    respond: respond_tx,
                },
                cx,
            );
            assert!(
                panel.threads[active].pending_permission.is_none(),
                "bypass 中は Blocked に積まない"
            );
        });
        assert_eq!(
            respond_rx.try_recv().ok(),
            Some(1),
            "Allow の添字で即応答する"
        );
        let _ = std::fs::remove_file(settings_path);
    }

    fn test_seat(mcp: Vec<acp_client::mcp::McpServerConfig>) -> SeatPolicy {
        SeatPolicy {
            id: "captain",
            mcp_servers: mcp,
            allowed_tools: vec!["fleet_list_tasks".into()],
            denied_notice: "断った:".into(),
            violation_notice: "漏れた:".into(),
        }
    }

    fn two_choice_request(
        title: &str,
        kind: Option<acp_client::ToolCallKind>,
        respond: mpsc::UnboundedSender<usize>,
    ) -> AgentEvent {
        mcp_approval(title, kind, "", false, respond)
    }

    fn mcp_approval(
        title: &str,
        kind: Option<acp_client::ToolCallKind>,
        tool_call_id: &str,
        mcp_tool: bool,
        respond: mpsc::UnboundedSender<usize>,
    ) -> AgentEvent {
        AgentEvent::PermissionRequest {
            title: title.into(),
            kind,
            paths: Vec::new(),
            diffs: Vec::new(),
            raw_input: None,
            tool_call_id: tool_call_id.into(),
            mcp_tool,
            options: vec![
                PermissionChoice {
                    label: "拒否".into(),
                    kind: PermissionKind::Reject,
                },
                PermissionChoice {
                    label: "許可".into(),
                    kind: PermissionKind::Allow,
                },
            ],
            respond,
        }
    }

    /// 席のスレッドの権限の問いは necoder が決まりで答える（FLEET-V2 §5.8-3）。人間には出さない。
    /// Bypass を選んでいても、席に座れば「聞いてくる」モードに寄り、編集は断られる。
    #[gpui::test]
    fn a_seated_thread_answers_permissions_by_its_seat(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "seat_permissions");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let (respond_tx, mut respond_rx) = mpsc::unbounded::<usize>();
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            panel.threads[active].permission_mode = "bypassPermissions".into();
            panel.assign_seat(active, test_seat(Vec::new()), cx);
            assert_eq!(panel.threads[active].permission_mode.as_ref(), "default");
            panel.on_event(
                active,
                two_choice_request("Edit src/main.rs", Some(acp_client::ToolCallKind::Edit), respond_tx.clone()),
                cx,
            );
            assert!(panel.threads[active].pending_permission.is_none(), "人間に聞かない");
            assert!(panel.threads[active].entries.iter().any(
                |entry| matches!(entry, Entry::Agent(text) if text.starts_with("断った:") && text.contains("Edit src/main.rs"))
            ));
            panel.on_event(
                active,
                two_choice_request("mcp__necoder__fleet_list_tasks", Some(acp_client::ToolCallKind::Other), respond_tx),
                cx,
            );
            assert!(panel.threads[active].pending_permission.is_none());
        });
        assert_eq!(respond_rx.try_recv().ok(), Some(0), "編集は拒否");
        assert_eq!(
            respond_rx.try_recv().ok(),
            Some(1),
            "席の道具は許可（今回だけ）"
        );
        let _ = std::fs::remove_file(settings_path);
    }

    /// Codex（codex-acp）の MCP の承認は、題名なし・種別「実行」・印つきで届き、先に届いた同じ id の
    /// 呼び出し（`mcp.<server>.<tool>`）と結んで裁く。necoder の道具は許可、他のサーバの道具と shell は拒否。
    #[gpui::test]
    fn codex_style_mcp_approvals_are_judged_by_the_call_they_belong_to(
        cx: &mut gpui::TestAppContext,
    ) {
        let settings_path = init_test_settings(cx, "seat_codex");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let (respond_tx, mut respond_rx) = mpsc::unbounded::<usize>();
        let started = |id: &str, title: &str| {
            AgentEvent::ToolStarted(acp_client::ToolCallInfo {
                id: id.into(),
                title: Some(title.into()),
                kind: Some(acp_client::ToolCallKind::Execute),
                locations: Vec::new(),
                diffs: Vec::new(),
                output: None,
                completed: None,
                parent: None,
            })
        };
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            panel.assign_seat(active, test_seat(Vec::new()), cx);
            let execute = Some(acp_client::ToolCallKind::Execute);
            panel.on_event(
                active,
                started("call-1", "mcp.necoder.fleet_list_tasks"),
                cx,
            );
            panel.on_event(
                active,
                mcp_approval(
                    "ツールの実行許可",
                    execute,
                    "call-1",
                    true,
                    respond_tx.clone(),
                ),
                cx,
            );
            panel.on_event(active, started("call-2", "mcp.computer-use.click"), cx);
            panel.on_event(
                active,
                mcp_approval(
                    "ツールの実行許可",
                    execute,
                    "call-2",
                    true,
                    respond_tx.clone(),
                ),
                cx,
            );
            panel.on_event(active, started("call-3", "echo fleet_list_tasks"), cx);
            panel.on_event(
                active,
                mcp_approval(
                    "echo fleet_list_tasks",
                    execute,
                    "call-3",
                    false,
                    respond_tx,
                ),
                cx,
            );
            assert!(
                panel.threads[active].pending_permission.is_none(),
                "どれも人間に聞かない"
            );
        });
        assert_eq!(respond_rx.try_recv().ok(), Some(1), "necoder の道具は許可");
        assert_eq!(
            respond_rx.try_recv().ok(),
            Some(0),
            "他の MCP サーバの道具は拒否"
        );
        assert_eq!(
            respond_rx.try_recv().ok(),
            Some(0),
            "印の無い実行は shell として拒否"
        );
        let _ = std::fs::remove_file(settings_path);
    }

    /// 席のセッションは席のモードと MCP だけで作る（ユーザーの Bypass と MCP サーバを持ち込まない）。
    #[gpui::test]
    fn seat_sessions_use_the_asking_mode_and_only_the_seat_tools(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "seat_preferences");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let server = |name: &str| acp_client::mcp::McpServerConfig {
            name: name.to_string(),
            source: acp_client::mcp::McpSource::Necoder,
            enabled: true,
            transport: acp_client::mcp::McpTransport::Stdio {
                command: "necoder".into(),
                args: vec!["mcp".into(), "--captain".into()],
                env: Default::default(),
            },
        };
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            let user_choice = acp_client::SessionPreferences {
                mode: Some("bypassPermissions".into()),
                mcp_servers: vec![server("higgsfield")],
                ..Default::default()
            };
            let unchanged = panel.seat_session_preferences(active, user_choice.clone(), cx);
            assert_eq!(
                unchanged.mode.as_deref(),
                Some("bypassPermissions"),
                "席でなければ触らない"
            );
            panel.assign_seat(active, test_seat(vec![server("necoder")]), cx);
            let seated = panel.seat_session_preferences(active, user_choice, cx);
            assert_eq!(seated.mode.as_deref(), Some("default"));
            assert_eq!(seated.mcp_servers, vec![server("necoder")]);
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// 席は 1 つ（付け替えると前のスレッドは席と前置きを失う）。改名した席のスレッドは普通に戻る（§5.8-5）。
    #[gpui::test]
    fn a_seat_follows_the_seat_not_the_name(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "seat_move");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let first = panel.active;
            let second = panel.new_thread_index(cx);
            panel.assign_seat(first, test_seat(Vec::new()), cx);
            panel.set_prompt_context(first, "ROLE".into());
            panel.assign_seat(second, test_seat(Vec::new()), cx);
            assert!(panel.threads[first].seat.is_none());
            assert!(
                !panel.prompt_context.contains_key(&panel.threads[first].id),
                "前置きも外す"
            );
            assert_eq!(panel.seat_thread("captain"), Some(second));

            panel.set_prompt_context(second, "ROLE".into());
            let theme = panel.theme.clone();
            let color = panel.threads[second].color;
            let editor = cx.new(|cx| {
                let mut editor = EditorView::plain(theme, color, true, cx);
                editor.set_plain_text("相談", cx);
                editor
            });
            panel.renaming = Some((second, editor));
            panel.confirm_rename(cx);
            assert!(panel.threads[second].seat.is_none(), "改名 = 席から降りる");
            assert!(!panel.prompt_context.contains_key(&panel.threads[second].id));
            assert_eq!(panel.seat_thread("captain"), None);
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// 会話の交代（FLEET-V2 §5.6）: 送信路と会話 id を捨てて区切りを残す。実行中は交代しない。
    #[gpui::test]
    fn rotating_forgets_the_conversation_but_not_while_running(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "seat_rotate");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            let (command_tx, _command_rx) = mpsc::unbounded::<SessionCommand>();
            panel.threads[active].command_tx = Some(command_tx);
            panel.threads[active].acp_session_id = Some("old-session".into());
            panel.threads[active].tokens_used = 90_000;
            panel.threads[active].running = true;
            assert!(!panel.rotate_thread_session(active, "交代".into(), cx));
            assert!(panel.threads[active].acp_session_id.is_some());
            panel.threads[active].running = false;
            assert!(panel.rotate_thread_session(active, "交代".into(), cx));
            let thread = &panel.threads[active];
            assert!(thread.command_tx.is_none() && thread.acp_session_id.is_none());
            assert_eq!(thread.tokens_used, 0);
            assert!(
                matches!(thread.entries.last(), Some(Entry::Notice(text)) if text.as_ref() == "交代"),
                "区切りは会話ではない 1 行（エージェントには送らない）"
            );
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// 見張り（FLEET-V2 §5.8-4）: 席で編集の道具が成功して終わったら、transcript に残してターンを止める。
    /// 断られた編集（失敗で終わる）と、読むだけの道具は見張りに掛からない。
    #[gpui::test]
    fn the_seat_watch_catches_an_edit_that_ran_without_asking(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "seat_watch");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let info = |id: &str, kind: Option<acp_client::ToolCallKind>, completed: Option<bool>| {
            acp_client::ToolCallInfo {
                id: id.into(),
                title: Some(format!("tool {id}")),
                kind,
                locations: Vec::new(),
                diffs: Vec::new(),
                output: None,
                completed,
                parent: None,
            }
        };
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            panel.assign_seat(active, test_seat(Vec::new()), cx);
            let (command_tx, mut command_rx) = mpsc::unbounded::<SessionCommand>();
            panel.threads[active].command_tx = Some(command_tx);
            panel.threads[active].running = true;
            let caught = |panel: &AgentPanel| {
                panel.threads[active]
                    .entries
                    .iter()
                    .filter(
                        |entry| matches!(entry, Entry::Agent(text) if text.starts_with("漏れた:")),
                    )
                    .count()
            };
            // 読むだけ・断られた編集は掛からない。
            panel.on_event(
                active,
                AgentEvent::ToolStarted(info("r", Some(acp_client::ToolCallKind::Read), None)),
                cx,
            );
            panel.on_event(
                active,
                AgentEvent::ToolUpdated(info("r", None, Some(true))),
                cx,
            );
            panel.on_event(
                active,
                AgentEvent::ToolStarted(info("d", Some(acp_client::ToolCallKind::Edit), None)),
                cx,
            );
            panel.on_event(
                active,
                AgentEvent::ToolUpdated(info("d", None, Some(false))),
                cx,
            );
            assert_eq!(caught(panel), 0);
            // 許可を求めずに成功した編集は掛かり、ターンを止める。
            panel.on_event(
                active,
                AgentEvent::ToolStarted(info("e", Some(acp_client::ToolCallKind::Edit), None)),
                cx,
            );
            panel.on_event(
                active,
                AgentEvent::ToolUpdated(info("e", None, Some(true))),
                cx,
            );
            assert_eq!(caught(panel), 1);
            assert!(
                matches!(command_rx.try_recv(), Ok(SessionCommand::Cancel)),
                "ターンを止める"
            );
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// 承認待ちの最中に bypass へ切り替えたら、その場で Allow が返って待ちが解ける
    /// （set_mode はターン中 deferred なので、これが無いと bypass にしても止まったまま）。
    #[gpui::test]
    fn switching_to_bypass_flushes_pending_permission(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "bypass_flush");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let (respond_tx, mut respond_rx) = mpsc::unbounded::<usize>();
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            panel.threads[active].pending_permission = Some(PendingPermission {
                remote_id: new_thread_id(),
                title: "Edit: main.rs".into(),
                diffs: Vec::new(),
                raw_input: None,
                options: vec![
                    PermissionChoice {
                        label: "拒否".into(),
                        kind: PermissionKind::Reject,
                    },
                    PermissionChoice {
                        label: "許可".into(),
                        kind: PermissionKind::Allow,
                    },
                ],
                respond: respond_tx,
                since: std::time::Instant::now(),
                chat_grantable: Vec::new(),
            });
            panel.select_option(Selector::Mode, "bypassPermissions".into(), cx);
            assert!(
                panel.threads[active].pending_permission.is_none(),
                "切り替えで待ちが解ける"
            );
        });
        assert_eq!(
            respond_rx.try_recv().ok(),
            Some(1),
            "Allow の添字で応答する"
        );
        let _ = std::fs::remove_file(settings_path);
    }

    /// 完了音は「このパネルが見えていないとき」に鳴らす。`window_active` は render でしか
    /// 更新されないので、**描かれていないパネルは古い値のまま**＝それだけを見ると永久に黙る
    /// （2026-09-18 の「Codex だと完了音が出ない」の正体。Fleet の追加エージェント・Task セル・
    /// 隠したチャット面は、窓がアクティブでも描かれない）。
    #[gpui::test]
    fn the_done_sound_rings_for_a_panel_that_is_not_on_screen(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "done-sound");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, _cx| {
            let active = panel.active;
            // 目の前で終わった＝鳴らさない（窓がアクティブ + 直前に描画されている）。
            panel.window_active = true;
            panel.last_rendered_at = Some(std::time::Instant::now());
            assert!(
                !panel.wants_done_sound(active),
                "見ている画面の完了では鳴らさない"
            );

            // 他アプリへ移っている＝鳴らす（従来からの主目的）。
            panel.window_active = false;
            assert!(
                panel.wants_done_sound(active),
                "他アプリにいる間の完了で鳴る"
            );

            // 窓はアクティブだが**このパネルは描かれていない**＝見えていないので鳴らす。
            // 描画が止まると `window_active` は更新されないため、ここが `true` のまま残る。
            panel.window_active = true;
            panel.last_rendered_at = None;
            assert!(
                panel.wants_done_sound(active),
                "画面に出ていないパネルの完了で鳴る（古い window_active に騙されない）"
            );

            panel.threads[active].muted = true;
            assert!(
                !panel.wants_done_sound(active),
                "ミュート中のスレッドは鳴らさない"
            );
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// 入力待ちの音は「気づけないとき」だけ鳴らす。見ているスレッドで鳴らすと、
    /// 承認カードが目の前に出ているのに音まで浴びることになる（P2 の「見ている画面に音は要らない」）。
    #[gpui::test]
    fn the_waiting_sound_only_rings_for_a_thread_you_cannot_see(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "waiting-sound");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let (respond, _rx) = mpsc::unbounded();
            let active = panel.active;
            panel.threads[active].pending_permission = Some(PendingPermission {
                remote_id: "waiting-sound".into(),
                title: "Bash".into(),
                diffs: vec![],
                raw_input: None,
                options: vec![],
                respond,
                since: std::time::Instant::now(),
                chat_grantable: Vec::new(),
            });
            // 「見えている」= 窓がアクティブ + 直前に描画された + そのスレッドが選ばれている。
            panel.window_active = true;
            panel.last_rendered_at = Some(std::time::Instant::now());
            assert!(
                !panel.wants_waiting_sound(active),
                "目の前で止まったスレッドでは鳴らさない"
            );

            panel.window_active = false;
            assert!(
                panel.wants_waiting_sound(active),
                "他アプリにいる間に止まったら鳴らす"
            );

            // 同じ窓でも別スレッドを見ているなら気づけない（完了音より広い条件はここが理由）。
            panel.window_active = true;
            panel.new_thread(cx);
            assert_ne!(panel.active, active, "新しいタブへ移っている");
            assert!(
                panel.wants_waiting_sound(active),
                "裏のタブで止まったら鳴らす"
            );

            panel.threads[active].muted = true;
            assert!(
                !panel.wants_waiting_sound(active),
                "ミュート中のスレッドは鳴らさない"
            );
            panel.threads[active].muted = false;

            panel.threads[active].pending_permission = None;
            assert!(
                !panel.wants_waiting_sound(active),
                "止まっていない（auto-allow で素通りした）なら鳴らさない"
            );
        });
        let _ = std::fs::remove_file(settings_path);
    }

    #[gpui::test]
    fn remote_permissions_reject_stale_and_persistent_approvals(cx: &mut gpui::TestAppContext) {
        let path = init_test_settings(cx, "remote-permissions");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let (tx, mut rx) = mpsc::unbounded();
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            panel.threads[active].pending_permission = Some(PendingPermission {
                remote_id: "permission-test".into(),
                title: "Bash".into(),
                diffs: vec![],
                raw_input: Some("{\"command\":\"echo safe\"}".into()),
                options: vec![
                    PermissionChoice {
                        label: "allow".into(),
                        kind: PermissionKind::Allow,
                    },
                    PermissionChoice {
                        label: "always".into(),
                        kind: PermissionKind::AllowAlways,
                    },
                    PermissionChoice {
                        label: "reject".into(),
                        kind: PermissionKind::Reject,
                    },
                ],
                respond: tx,
                since: std::time::Instant::now(),
                chat_grantable: Vec::new(),
            });
            let id = panel.threads[active].id.clone();
            let detail = panel.remote_thread(&id, cx).unwrap();
            assert_eq!(detail["permission"]["options"].as_array().unwrap().len(), 2);
            let mut params = serde_json::json!({ "thread_id": id, "turn_id": detail["turn_id"],
                "permission_id": "old-permission", "option_id": "permission-test:0" });
            assert!(panel
                .remote_command("permission_response", &params, cx)
                .unwrap_err()
                .to_string()
                .contains("stale_permission"));
            params["permission_id"] = "permission-test".into();
            params["option_id"] = "permission-test:1".into();
            assert!(panel
                .remote_command("permission_response", &params, cx)
                .unwrap_err()
                .to_string()
                .contains("forbidden"));
            params["option_id"] = "permission-test:0".into();
            panel.threads[active]
                .pending_permission
                .as_mut()
                .unwrap()
                .raw_input = None;
            assert!(panel
                .remote_command("permission_response", &params, cx)
                .unwrap_err()
                .to_string()
                .contains("forbidden"));
            params["option_id"] = "permission-test:2".into();
            panel
                .remote_command("permission_response", &params, cx)
                .unwrap();
            assert!(panel.threads[active].pending_permission.is_none());
            assert!(panel
                .remote_command("permission_response", &params, cx)
                .is_err());
            params["turn_id"] = "old-turn".into();
            assert!(panel
                .remote_command("interrupt", &params, cx)
                .unwrap_err()
                .to_string()
                .contains("stale_turn"));
        });
        assert_eq!(rx.try_recv().ok(), Some(2));
        let _ = std::fs::remove_file(path);
    }

    fn elicitation_choice(value: &str) -> acp_client::ElicitationChoice {
        acp_client::ElicitationChoice {
            value: value.to_string(),
            title: value.to_string(),
            description: None,
        }
    }

    /// 単一選択の質問 1 つ（`custom` = Other 欄の名前）。
    fn single_question(name: &str, options: &[&str], custom: Option<&str>) -> ElicitationField {
        ElicitationField {
            name: name.to_string(),
            label: name.to_string(),
            options: options
                .iter()
                .map(|option| elicitation_choice(option))
                .collect(),
            multi: false,
            custom_answer: custom.map(str::to_string),
        }
    }

    /// `index` 番のスレッドへ届いた体の質問（実物と同じ組み立て・自由入力欄の購読つき）。
    fn test_question(
        panel: &AgentPanel,
        index: usize,
        message: &str,
        fields: Vec<ElicitationField>,
        respond: mpsc::UnboundedSender<Option<Vec<(String, Vec<String>)>>>,
        cx: &mut Context<AgentPanel>,
    ) -> PendingElicitation {
        let thread = &panel.threads[index];
        PendingElicitation::new(
            &thread.id,
            message.to_string(),
            fields,
            respond,
            &panel.theme,
            thread.color,
            cx,
        )
    }

    /// サブエージェントの手順（O17）: 親の Task の下に畳む。親が居ない手順は普通の手順のまま、
    /// 更新で親が分かった手順も親の下へ。⌘F が畳んだ手順に当たったら親を開いて親の行へ動く。
    #[gpui::test]
    fn subagent_steps_fold_under_their_parent(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "subagent_steps");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let tool = |id: &str, title: &str, parent: Option<&str>| ToolCallInfo {
            id: id.to_string(),
            title: (!title.is_empty()).then(|| title.to_string()),
            kind: None,
            locations: Vec::new(),
            diffs: Vec::new(),
            output: None,
            completed: None,
            parent: parent.map(str::to_string),
        };
        let base = panel.update(cx, |panel, cx| {
            let active = panel.active;
            let base = panel.threads[active].entries.len();
            for event in [
                AgentEvent::ToolStarted(tool("task", "Task 調べて", None)),
                AgentEvent::ToolStarted(tool("read", "Read src/lib.rs", Some("task"))),
                AgentEvent::ToolStarted(tool("main", "Edit main.rs", None)),
                AgentEvent::ToolStarted(tool("grep", "Grep needle", Some("task"))),
                AgentEvent::ToolStarted(tool("orphan", "Read orphan.rs", Some("gone"))),
                AgentEvent::ToolStarted(tool("late", "Bash ls", None)),
                AgentEvent::ToolUpdated(tool("late", "", Some("task"))),
            ] {
                panel.on_event(active, event, cx);
            }
            let entries = &panel.threads[active].entries;
            let parents: Vec<Option<&str>> = entries[base..]
                .iter()
                .map(|entry| match entry {
                    Entry::Step { parent, .. } => parent.as_deref(),
                    _ => None,
                })
                .collect();
            assert_eq!(
                parents,
                [None, Some("task"), None, Some("task"), None, Some("task")],
                "親の居ない手順（gone）は普通の手順・更新で分かった親は付く"
            );
            assert_eq!(
                subagent_step_indices(entries, base, "task"),
                vec![base + 1, base + 3, base + 5]
            );
            let color = panel.active_color();
            assert!(panel
                .render_subagent_steps(base, &"task".into(), color, cx)
                .is_some());
            assert!(
                panel
                    .render_subagent_steps(base + 2, &"main".into(), color, cx)
                    .is_none(),
                "子の無い手順には出さない"
            );
            assert!(!panel.is_subagent_expanded(base), "既定は畳む");
            base
        });
        panel.update_in(cx, |panel, window, cx| {
            panel.debug_find_in_transcript("needle", window, cx);
            panel.step_transcript_match(1, cx);
            assert!(
                panel.is_subagent_expanded(base),
                "畳んだ手順に当たったら親を開く"
            );
            assert_eq!(
                panel.reveal_subagent_step(base + 3),
                base,
                "描いている行は親"
            );
            assert_eq!(panel.reveal_subagent_step(base + 2), base + 2);
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// エージェントを決めた新規スレッド（B28）: 新しいタブがそのエージェントで開く（既定と同じなら
    /// 差し替えない）。先張りで本物のエージェントを起こさないよう prewarm は切る。
    #[gpui::test]
    fn a_new_thread_can_start_on_a_chosen_agent(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "necoder_agent_thread_with_{}_{}.json",
            std::process::id(),
            now_unix_ms()
        ));
        std::fs::write(&path, r#"{"onboarded":true,"agent_prewarm":false}"#).unwrap();
        cx.update(|cx| settings::init(Some(path.clone()), None, cx));
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let before = panel.threads.len();
            panel.new_thread_with_agent("Codex", cx);
            assert_eq!(panel.threads.len(), before + 1, "新しいタブ");
            assert_eq!(panel.threads[panel.active].agent.as_ref(), "Codex");
            let default_agent = panel.threads[panel.active].agent.clone();
            panel.new_thread_with_agent(default_agent.as_ref(), cx);
            assert_eq!(panel.threads.len(), before + 2);
            assert_eq!(panel.threads[panel.active].agent, default_agent);
        });
        let _ = std::fs::remove_file(path);
    }

    /// スマホの新しいスレッド（`remote.rs`）の試験の下ごしらえ: 足したエージェント 2 つ（Alpha が既定）と
    /// それぞれの記憶、Alpha の在庫（モデル 3 つ・思考量 3 段・権限モード 3 つ）を持つパネル。
    fn remote_new_thread_panel<'a>(
        cx: &'a mut gpui::TestAppContext,
        label: &str,
    ) -> (Entity<AgentPanel>, &'a mut gpui::VisualTestContext, PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "necoder_agent_remote_{label}_{}_{}.json",
            std::process::id(),
            now_unix_ms()
        ));
        std::fs::write(
            &path,
            r#"{"onboarded":true,"agent_prewarm":false,"default_agent":"Alpha Harness",
                "enabled_agents":["alpha","beta"],
                "agent_servers":{"alpha":{"name":"Alpha Harness","command":"definitely-not-alpha"},
                                 "beta":{"name":"Beta Harness","command":"definitely-not-beta"}},
                "agent_config_defaults":{"alpha":{"model":"a-large","effort":"high","mode":"default"},
                                         "beta":{"model":"b-small"}}}"#,
        )
        .expect("設定を書ける");
        cx.update(|cx| settings::init(Some(path.clone()), None, cx));
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            let key = panel.prospective_stock_key(&panel.threads[active], cx);
            let (command_tx, _command_rx) = futures::channel::mpsc::unbounded();
            panel.threads[active].stock_key = Some(key);
            panel.threads[active].command_tx = Some(command_tx);
            panel.on_event(
                active,
                AgentEvent::Configs(vec![
                    config(
                        ConfigCategory::Model,
                        "a-large",
                        &[
                            ("a-large", "Alpha Large"),
                            ("a-small", "Alpha Small"),
                            ("a-max", "Alpha Max"),
                        ],
                    ),
                    config(
                        ConfigCategory::ThoughtLevel,
                        "high",
                        &[("low", "Low"), ("medium", "Medium"), ("high", "High")],
                    ),
                ]),
                cx,
            );
            panel.on_event(
                active,
                AgentEvent::Modes {
                    modes: vec![
                        ("default".into(), "Default".into()),
                        ("plan".into(), "Plan Mode".into()),
                        ("bypassPermissions".into(), "Bypass Permissions".into()),
                    ],
                    current: "default".into(),
                },
                cx,
            );
            panel.threads[active].command_tx = None;
        });
        (panel, cx, path)
    }

    /// snapshot のシートの中身: 使えるエージェントそれぞれの初期値と、在庫にある選択肢だけ（在庫の無い
    /// Beta は空＝候補を作らない）。聞かずに進めるモードは、初期値でなければ選べない行。
    #[gpui::test]
    fn remote_new_thread_options_come_from_the_stock(cx: &mut gpui::TestAppContext) {
        let (panel, cx, path) = remote_new_thread_panel(cx, "options");
        panel.update(cx, |panel, cx| {
            let options = panel.remote_new_thread_options(cx);
            let agents = options["agents"].as_array().expect("エージェントの一覧");
            let alpha = agents
                .iter()
                .find(|agent| agent["name"] == "Alpha Harness")
                .expect("Alpha");
            assert_eq!(alpha["default"], true);
            assert_eq!(alpha["model"]["current"], "a-large");
            assert_eq!(alpha["model"]["label"], "Alpha Large");
            assert_eq!(alpha["model"]["choices"].as_array().map(Vec::len), Some(3));
            assert_eq!(alpha["effort"]["label"], "High");
            assert_eq!(alpha["mode"]["current"], "default");
            let bypass = alpha["mode"]["choices"]
                .as_array()
                .and_then(|choices| {
                    choices
                        .iter()
                        .find(|choice| choice["id"] == "bypassPermissions")
                })
                .expect("bypass も行としては出す");
            assert_eq!(bypass["allowed"], false, "スマホからは上げさせない");
            let beta = agents
                .iter()
                .find(|agent| agent["name"] == "Beta Harness")
                .expect("Beta");
            assert_eq!(beta["default"], false);
            assert_eq!(beta["model"]["current"], "b-small", "Beta の記憶");
            assert_eq!(
                beta["model"]["choices"].as_array().map(Vec::len),
                Some(0),
                "在庫が無ければ候補を作らない"
            );
        });
        let _ = std::fs::remove_file(path);
    }

    /// スマホで選んだモデル・思考量・権限モードで作り、記憶にも書く。Mac で見ているタブは動かさない。
    /// 別のエージェントを選んだら、そのエージェントの記憶で開く（既定のエージェントの値を持ち込まない）。
    #[gpui::test]
    fn remote_new_thread_takes_the_chosen_settings(cx: &mut gpui::TestAppContext) {
        let (panel, cx, path) = remote_new_thread_panel(cx, "chosen");
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            let created = panel
                .remote_command(
                    "new_thread",
                    &serde_json::json!({"agent": "Alpha Harness", "model": "a-small",
                        "effort": "low", "mode": "plan"}),
                    cx,
                )
                .expect("作れる");
            assert_eq!(panel.active, active, "Mac のタブは動かさない");
            let id = created["thread_id"].as_str().expect("ID");
            let index = panel.thread_index_by_id(id).expect("作ったスレッド");
            let thread = &panel.threads[index];
            assert_eq!(thread.agent.as_ref(), "Alpha Harness");
            assert_eq!(thread.model.as_ref(), "a-small");
            assert_eq!(thread.effort.as_ref(), "low");
            assert_eq!(thread.permission_mode.as_ref(), "plan");
            let defaults = settings::get(cx).agent_config_defaults;
            assert_eq!(
                defaults["alpha"]["model"], "a-small",
                "ピルで選んだのと同じく覚える"
            );

            let created = panel
                .remote_command(
                    "new_thread",
                    &serde_json::json!({"agent": "Beta Harness"}),
                    cx,
                )
                .expect("作れる");
            let index = panel
                .thread_index_by_id(created["thread_id"].as_str().expect("ID"))
                .expect("作ったスレッド");
            assert_eq!(panel.threads[index].agent.as_ref(), "Beta Harness");
            assert_eq!(
                panel.threads[index].model.as_ref(),
                "b-small",
                "Beta の記憶（Alpha のモデルを持ち込まない）"
            );
        });
        let _ = std::fs::remove_file(path);
    }

    /// 広告に無い値・聞かずに進めるモードへの引き上げ・使えないエージェントは、作る前に断る（空のタブを
    /// 残さない）。
    #[gpui::test]
    fn remote_new_thread_refuses_before_creating(cx: &mut gpui::TestAppContext) {
        let (panel, cx, path) = remote_new_thread_panel(cx, "refuse");
        panel.update(cx, |panel, cx| {
            let count = panel.threads.len();
            for (params, error) in [
                (
                    serde_json::json!({"agent": "Alpha Harness", "model": "made-up"}),
                    "setting_unavailable",
                ),
                (
                    serde_json::json!({"agent": "Alpha Harness", "mode": "bypassPermissions"}),
                    "mode_needs_mac",
                ),
                (serde_json::json!({"agent": "Nobody"}), "unknown_agent"),
            ] {
                let refused = panel
                    .remote_command("new_thread", &params, cx)
                    .expect_err("断る");
                assert_eq!(refused.to_string(), error);
            }
            assert_eq!(panel.threads.len(), count, "空のタブを残さない");
        });
        let _ = std::fs::remove_file(path);
    }

    /// 会話の画面から設定を変える: モデルは Mac で見ていないスレッドにも効き、Mac のタブは動かさない。
    /// 会話の後のエージェントと、聞かずに進めるモードへの引き上げは断る。
    #[gpui::test]
    fn remote_set_setting_changes_only_that_thread(cx: &mut gpui::TestAppContext) {
        let (panel, cx, path) = remote_new_thread_panel(cx, "set");
        panel.update(cx, |panel, cx| {
            let first = panel.active;
            panel.add_thread(cx);
            let second = panel.active;
            let id = panel.threads[first].id.clone();
            let detail = panel.remote_thread(&id, cx).expect("詳細");
            assert_eq!(detail["settings"]["model"]["label"], "Alpha Large");
            assert_eq!(detail["settings"]["agent"]["fixed"], false, "会話の前は変えられる");
            let set = |panel: &mut AgentPanel, setting: &str, value: &str, cx: &mut Context<AgentPanel>| {
                let turn = crate::remote::turn_id(&panel.threads[first]);
                panel.remote_command(
                    "set_setting",
                    &serde_json::json!({"thread_id": id, "turn_id": turn, "setting": setting, "value": value}),
                    cx,
                )
            };
            set(panel, "model", "a-max", cx).expect("変えられる");
            assert_eq!(panel.threads[first].model.as_ref(), "a-max");
            assert_eq!(panel.active, second, "Mac のタブは動かさない");
            assert_eq!(
                set(panel, "mode", "bypassPermissions", cx).expect_err("断る").to_string(),
                "mode_needs_mac"
            );
            set(panel, "mode", "plan", cx).expect("下げるのはよい");
            assert_eq!(panel.threads[first].permission_mode.as_ref(), "plan");
            panel.threads[first].entries.push(Entry::User("こんにちは".into()));
            assert_eq!(
                set(panel, "agent", "Beta Harness", cx).expect_err("断る").to_string(),
                "agent_fixed"
            );
        });
        let _ = std::fs::remove_file(path);
    }

    /// スマホ（リモート管制）の質問にも書いて答えられる（O17）: Other 欄つきの質問だけ書け、
    /// 質問ごとに「選ぶ か 書く」のどちらかが要る。書いた文字は Other 欄の名前で返る。
    #[gpui::test]
    fn remote_questions_take_written_answers(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        let path = init_test_settings(cx, "remote-question-custom");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let (respond, mut answers) = mpsc::unbounded::<Option<Vec<(String, Vec<String>)>>>();
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            let mut pending = test_question(
                panel,
                active,
                "どうする？",
                vec![
                    single_question("question_0", &["A", "B"], Some("question_0_custom")),
                    single_question("question_1", &["X", "Y"], None),
                ],
                respond,
                cx,
            );
            pending.remote_id = "q-remote".into();
            panel.threads[active].pending_elicitation = Some(pending);
            let id = panel.threads[active].id.clone();
            let detail = panel.remote_thread(&id, cx).expect("詳細");
            assert_eq!(detail["question"]["fields"][0]["custom"], true);
            assert_eq!(detail["question"]["fields"][1]["custom"], false);
            let answer = |selections: serde_json::Value, custom: serde_json::Value| {
                json!({ "thread_id": id, "turn_id": detail["turn_id"], "question_id": "q-remote",
                    "selections": selections, "custom": custom })
            };
            let error = |panel: &mut AgentPanel, params, cx: &mut Context<AgentPanel>| {
                panel
                    .remote_command("question_response", &params, cx)
                    .expect_err("受け付けない")
                    .to_string()
            };
            assert!(error(
                panel,
                answer(
                    json!({"question_0": "A", "question_1": "X"}),
                    json!({"question_1": "Z"})
                ),
                cx
            )
            .contains("invalid_answer"));
            assert!(error(
                panel,
                answer(
                    json!({"question_0": "", "question_1": "X"}),
                    json!({"question_0": "  "})
                ),
                cx
            )
            .contains("answer_required"));
            assert!(
                error(panel, answer(json!({"question_9": "X"}), json!({})), cx)
                    .contains("invalid_answers")
            );
            assert!(panel.threads[active].pending_elicitation.is_some());
            panel
                .remote_command(
                    "question_response",
                    &answer(
                        json!({"question_0": "", "question_1": "Y"}),
                        json!({"question_0": " 自分の案 "}),
                    ),
                    cx,
                )
                .expect("書いた答えと選んだ答え");
            assert!(panel.threads[active].pending_elicitation.is_none());
        });
        assert_eq!(
            answers.try_recv().ok().flatten(),
            Some(vec![
                (
                    "question_0_custom".to_string(),
                    vec!["自分の案".to_string()]
                ),
                ("question_1".to_string(), vec!["Y".to_string()]),
            ])
        );
        let _ = std::fs::remove_file(path);
    }

    /// 質問カードの自由入力（O17）: 書いた文字は Other 欄の名前で返り、選択と両方あれば両方返る。
    /// 選ばずに書いた答えは Enter で確定し、フォーカスは composer へ戻る（入力欄はカードと消える）。
    /// 空白だけは書いたうちに数えない。
    #[gpui::test]
    fn question_cards_take_a_written_answer(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "elicit_custom");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        cx.update(|window, _cx| window.activate_window());
        let (respond, mut answers) = mpsc::unbounded::<Option<Vec<(String, Vec<String>)>>>();
        let ask = |fields: Vec<ElicitationField>,
                   respond: mpsc::UnboundedSender<Option<Vec<(String, Vec<String>)>>>,
                   cx: &mut gpui::VisualTestContext| {
            panel.update(cx, |panel, cx| {
                let index = panel.active;
                let pending = test_question(panel, index, "どうする？", fields, respond, cx);
                panel.threads[index].pending_elicitation = Some(pending);
            });
        };
        let input = |field: &str, cx: &mut gpui::VisualTestContext| {
            panel.read_with(cx, |panel, _| {
                panel.threads[panel.active]
                    .pending_elicitation
                    .as_ref()
                    .and_then(|pending| pending.custom_inputs.get(field).cloned())
                    .expect("Other 欄の付いた質問には入力欄がある")
            })
        };
        let write = |field: &str, text: &str, cx: &mut gpui::VisualTestContext| {
            let editor = input(field, cx);
            editor.update(cx, |editor, cx| editor.set_plain_text(text, cx));
            cx.run_until_parked();
        };

        // ① 選ばずに書いて Enter = 書いた文字が答え。
        ask(
            vec![single_question(
                "question_0",
                &["A", "B"],
                Some("question_0_custom"),
            )],
            respond.clone(),
            cx,
        );
        let editor = input("question_0", cx);
        cx.update(|window, cx| {
            let handle = editor.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        });
        write("question_0", "   ", cx);
        panel.update(cx, |panel, cx| {
            assert!(
                !panel.submit_elicitation_at(panel.active, cx),
                "空白だけでは答えたうちに入らない"
            );
        });
        write("question_0", "  C でいく ", cx);
        editor.update(cx, |_, cx| cx.emit(ComposerEvent::Submit));
        cx.run_until_parked();
        assert_eq!(
            answers.try_recv().ok().flatten(),
            Some(vec![(
                "question_0_custom".to_string(),
                vec!["C でいく".to_string()]
            )])
        );
        panel.update_in(cx, |panel, window, cx| {
            assert!(panel.threads[panel.active].pending_elicitation.is_none());
            assert!(
                panel.composer.read(cx).focus_handle(cx).is_focused(window),
                "確定したら composer へ戻る"
            );
        });

        // ② 書いてから案を押す = 案が答え・書いた文字は添えて返す（押した瞬間に確定は従来どおり）。
        ask(
            vec![single_question(
                "question_0",
                &["A", "B"],
                Some("question_0_custom"),
            )],
            respond.clone(),
            cx,
        );
        write("question_0", "急ぎで", cx);
        panel.update(cx, |panel, cx| {
            panel.choose_elicitation_option("question_0".into(), "B".into(), cx);
        });
        assert_eq!(
            answers.try_recv().ok().flatten(),
            Some(vec![
                ("question_0".to_string(), vec!["B".to_string()]),
                ("question_0_custom".to_string(), vec!["急ぎで".to_string()]),
            ])
        );

        // ③ 質問が 2 つ: 片方は選び、片方は書くだけでも答えそろう。
        ask(
            vec![
                single_question("question_0", &["A", "B"], Some("question_0_custom")),
                single_question("question_1", &["X", "Y"], Some("question_1_custom")),
            ],
            respond,
            cx,
        );
        panel.update(cx, |panel, cx| {
            panel.choose_elicitation_option("question_0".into(), "A".into(), cx);
            assert!(
                !panel.submit_elicitation_at(panel.active, cx),
                "2 つ目がまだ"
            );
        });
        write("question_1", "Z にしたい", cx);
        panel.update(cx, |panel, cx| {
            assert!(panel.submit_elicitation_at(panel.active, cx));
        });
        assert_eq!(
            answers.try_recv().ok().flatten(),
            Some(vec![
                ("question_0".to_string(), vec!["A".to_string()]),
                (
                    "question_1_custom".to_string(),
                    vec!["Z にしたい".to_string()]
                ),
            ])
        );
        let _ = std::fs::remove_file(settings_path);
    }

    /// 複数選択の質問は **押すたびにトグル**し、確定は「これで回答」でだけ起きること。
    /// 単一選択と同じ「押した瞬間に送る」だと 1 つ目を選んだ時点で答えが確定してしまう。
    #[gpui::test]
    fn multi_select_question_toggles_and_waits_for_submit(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "elicit_multi");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let (respond, mut answers) = mpsc::unbounded::<Option<Vec<(String, Vec<String>)>>>();
        panel.update(cx, |panel, cx| {
            let index = panel.active;
            let pending = test_question(
                panel,
                index,
                "入れる機能は？",
                vec![ElicitationField {
                    name: "question_0".into(),
                    label: "機能".into(),
                    options: vec![
                        elicitation_choice("検索"),
                        elicitation_choice("Git"),
                        elicitation_choice("LSP"),
                    ],
                    multi: true,
                    custom_answer: None,
                }],
                respond,
                cx,
            );
            panel.threads[index].pending_elicitation = Some(pending);
            assert!(
                panel.render_elicitation_card(cx).is_some(),
                "複数選択の質問もカードで出る（以前は acp_client が弾いて出なかった）"
            );

            panel.choose_elicitation_option("question_0".into(), "検索".into(), cx);
            assert!(
                panel.threads[index].pending_elicitation.is_some(),
                "1 つ押しただけでは確定しない"
            );
            panel.choose_elicitation_option("question_0".into(), "LSP".into(), cx);
            panel.choose_elicitation_option("question_0".into(), "検索".into(), cx); // 押し直し = 外す
            assert_eq!(
                panel.threads[index]
                    .pending_elicitation
                    .as_ref()
                    .and_then(|pending| pending.selections.get("question_0")),
                Some(&vec!["LSP".to_string()]),
                "押し直しで外れ、残りだけが選択に残る"
            );

            panel.submit_elicitation(cx);
            assert!(
                panel.threads[index].pending_elicitation.is_none(),
                "「これで回答」でカードが畳まれる"
            );
        });
        assert_eq!(
            answers.try_recv().ok().flatten(),
            Some(vec![("question_0".to_string(), vec!["LSP".to_string()])]),
            "選んだ値の並びがそのまま応答へ渡る"
        );
        let _ = std::fs::remove_file(settings_path);
    }

    /// 単一選択が 1 つだけの質問（4 択）は従来どおり押した瞬間に確定すること（回帰よけ）。
    #[gpui::test]
    fn single_select_question_still_submits_on_click(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "elicit_single");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let (respond, mut answers) = mpsc::unbounded::<Option<Vec<(String, Vec<String>)>>>();
        panel.update(cx, |panel, cx| {
            let index = panel.active;
            let pending = test_question(
                panel,
                index,
                "どちらにする？",
                vec![single_question("question_0", &["A", "B"], None)],
                respond,
                cx,
            );
            panel.threads[index].pending_elicitation = Some(pending);
            panel.choose_elicitation_option("question_0".into(), "B".into(), cx);
            assert!(panel.threads[index].pending_elicitation.is_none());
        });
        assert_eq!(
            answers.try_recv().ok().flatten(),
            Some(vec![("question_0".to_string(), vec!["B".to_string()])]),
            "単一選択も要素 1 つの並びで返す"
        );
        let _ = std::fs::remove_file(settings_path);
    }

    /// 設定変更で本文のキャッシュを作り直し、開いている会話へ反映する。無関係な設定では捨てない。
    #[gpui::test]
    fn transcript_font_sizes_follow_saved_settings(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "transcript_fonts");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let cached_text = panel.update(cx, |panel, cx| {
            assert_eq!(panel.transcript_font_sizes, (15.0, 13.0));
            panel.threads[panel.active]
                .entries
                .push(Entry::Agent("返答本文".into()));
            let _element = panel.push_selectable("返答本文".into(), Vec::new(), cx);
            let cached_text = panel
                .styled_text_cache
                .borrow()
                .items
                .values()
                .next()
                .unwrap()
                .2
                .entity_id();
            settings::set_user_value(cx, "tab_size", serde_json::json!(2)).unwrap();
            cached_text
        });
        cx.run_until_parked();
        panel.update(cx, |panel, cx| {
            assert!(panel
                .styled_text_cache
                .borrow()
                .items
                .values()
                .any(|(_, _, text)| text.entity_id() == cached_text));
            settings::set_user_value(cx, "agent_user_font_size", serde_json::json!(18)).unwrap();
            settings::set_user_value(cx, "agent_font_size", serde_json::json!(16.5)).unwrap();
        });
        cx.run_until_parked();
        panel.update(cx, |panel, _cx| {
            assert_eq!(panel.transcript_font_sizes, (18.0, 16.5));
            assert!(panel
                .styled_text_cache
                .borrow()
                .items
                .values()
                .all(|(_, _, text)| text.entity_id() != cached_text));
            assert!(matches!(
                panel.threads[panel.active].entries.last(),
                Some(Entry::Agent(text)) if text == "返答本文"
            ));
        });
        let saved = settings_core::SettingsStore::from_json_layers(&[
            &std::fs::read_to_string(&settings_path).unwrap(),
        ])
        .unwrap();
        assert_eq!(saved.settings().agent_font_sizes(), (18.0, 16.5));
        std::fs::remove_file(settings_path).unwrap();
    }

    fn init_test_settings(cx: &mut gpui::TestAppContext, label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "necoder_agent_{label}_{}_{}.json",
            std::process::id(),
            now_unix_ms()
        ));
        std::fs::write(&path, r#"{"onboarded":true}"#).unwrap();
        cx.update(|cx| settings::init(Some(path.clone()), None, cx));
        path
    }

    fn config(category: ConfigCategory, current: &str, choices: &[(&str, &str)]) -> ConfigOption {
        ConfigOption {
            config_id: format!("{category:?}"),
            name: format!("{category:?}"),
            description: None,
            category,
            kind: acp_client::ConfigKind::Select {
                current: current.to_string(),
                choices: choices
                    .iter()
                    .map(|(id, name)| acp_client::ConfigChoice {
                        value_id: id.to_string(),
                        name: name.to_string(),
                        description: None,
                    })
                    .collect(),
            },
        }
    }

    /// 実機の Claude Code の語彙をそのまま流す回帰テスト。
    ///
    /// 「毎回勝手に Fable になる」の再現と根治の確認。value_id は `opus[1m]`、表示名は
    /// `Opus (1M context)` と綴りが違う。保存・比較・送信を **value_id 一本**にしたので、
    /// エージェントが Fable を current として広告してきても選択は動かず、`set_config` で
    /// エージェント側を合わせに行く。ピルの表示だけが表示名になる。
    #[gpui::test]
    fn claude_code_value_ids_survive_advertisement(cx: &mut gpui::TestAppContext) {
        let path = init_test_settings(cx, "configs-value-id");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            let (command_tx, mut command_rx) = futures::channel::mpsc::unbounded();
            panel.threads[active].command_tx = Some(command_tx);
            // エージェントが自分の既定（Fable / high）を current として広告してくる。
            let advertise = || {
                vec![
                    config(
                        ConfigCategory::Model,
                        "fable",
                        &[
                            ("default", "Default (recommended)"),
                            ("opus", "Opus"),
                            ("opus[1m]", "Opus (1M context)"),
                            ("fable", "Fable"),
                        ],
                    ),
                    config(
                        ConfigCategory::ThoughtLevel,
                        "high",
                        &[("high", "High"), ("xhigh", "Xhigh")],
                    ),
                ]
            };
            panel.on_event(active, AgentEvent::Configs(advertise()), cx);
            // 何も選んでいないので広告 current をそのまま採る。
            assert_eq!(panel.threads[active].model.as_ref(), "fable");

            // ピルで 1M 版を選ぶ（メニュー行が渡すのは value_id）。
            panel.select_option(Selector::Model, "opus[1m]".into(), cx);
            panel.select_option(Selector::Effort, "xhigh".into(), cx);

            // 保存されるのは value_id そのまま。角括弧も落とさない。
            let defaults = settings::get(cx).agent_config_defaults;
            assert_eq!(defaults["claude"]["model"], "opus[1m]");
            assert_eq!(defaults["claude"]["effort"], "xhigh");

            // 次のセッションも「自分の既定は Fable」と言ってくるが、選択は動かない。
            panel.on_event(active, AgentEvent::Configs(advertise()), cx);
            let thread = &panel.threads[active];
            assert_eq!(thread.model.as_ref(), "opus[1m]", "選択は広告で動かない");
            assert_eq!(thread.effort.as_ref(), "xhigh");
            // 表示は広告の表示名へ引き直す（保存はしない）。
            assert_eq!(
                panel.selector_label(Selector::Model, cx).as_ref(),
                "Opus (1M context)"
            );
            assert_eq!(panel.selector_label(Selector::Effort, cx).as_ref(), "Xhigh");

            let sent: Vec<String> = std::iter::from_fn(|| command_rx.try_recv().ok())
                .filter_map(|command| match command {
                    SessionCommand::SetConfig {
                        value: ConfigValue::Id(value_id),
                        ..
                    } => Some(value_id),
                    _ => None,
                })
                .collect();
            assert_eq!(
                sent,
                vec!["opus[1m]", "xhigh", "opus[1m]", "xhigh"],
                "ピル選択時と、再広告で current がずれている時の両方で合わせに行く"
            );
        });
        let _ = std::fs::remove_file(path);
    }

    /// issue #38 H3: モデルの在庫は接続ごとに分かれる。接続を替えると、まだセッションの無いタブにも、
    /// 前の接続で立てたスレッド自身の広告にも、前の接続のモデルを出さない。戻せば元の在庫が出る。
    /// エージェントのピルには接続の名前が付く（中身が Claude でないことを隠さない）。
    #[gpui::test]
    fn the_model_stock_is_split_by_connection(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "necoder_agent_connection_stock_{}_{}.json",
            std::process::id(),
            now_unix_ms()
        ));
        std::fs::write(
            &path,
            r#"{"onboarded":true,"connections":{"glm":{"name":"GLM","preset":"zai-coding-plan",
                "protocol":"anthropic","base_url":"https://api.z.ai/api/anthropic"}}}"#,
        )
        .unwrap();
        cx.update(|cx| settings::init(Some(path.clone()), None, cx));
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let claude_models = || {
            vec![config(
                ConfigCategory::Model,
                "opus",
                &[("opus", "Opus"), ("fable", "Fable")],
            )]
        };
        let glm_models = || {
            vec![config(
                ConfigCategory::Model,
                "glm-5.3",
                &[("glm-5.3", "GLM-5.3"), ("glm-5.3-flash", "GLM-5.3 Flash")],
            )]
        };
        let labels = |panel: &AgentPanel, cx: &App| -> Vec<String> {
            panel
                .selector_choices(Selector::Model, cx)
                .into_iter()
                .map(|choice| choice.label.to_string())
                .collect()
        };
        // 自分のログインのセッションが広告した一覧を控える（立てた時の鍵 = 今の設定の鍵）。
        let start = |panel: &mut AgentPanel, index: usize, cx: &mut Context<AgentPanel>| {
            let key = panel.prospective_stock_key(&panel.threads[index], cx);
            let (command_tx, _command_rx) = futures::channel::mpsc::unbounded();
            panel.threads[index].stock_key = Some(key);
            panel.threads[index].command_tx = Some(command_tx);
        };
        panel.update(cx, |panel, cx| {
            let first = panel.active;
            start(panel, first, cx);
            panel.on_event(first, AgentEvent::Configs(claude_models()), cx);
            panel.threads[first].command_tx = None;
            panel.add_thread(cx);
            assert_eq!(labels(panel, cx), vec!["Opus", "Fable"], "同じ鍵の在庫");
            assert_eq!(panel.active_connection_name(cx), None);
        });
        // Claude Code の接続を GLM にする。
        cx.update(|_window, cx| {
            settings::set_agent_connection(cx, "claude", Some("glm")).expect("書ける")
        });
        panel.update(cx, |panel, cx| {
            assert!(
                labels(panel, cx).is_empty(),
                "別の接続のモデルを出さない（GLM の一覧はまだ届いていない）"
            );
            assert_eq!(
                panel.active_connection_name(cx).as_deref(),
                Some("GLM"),
                "ピルに接続の名前"
            );
            let second = panel.active;
            start(panel, second, cx);
            panel.on_event(second, AgentEvent::Configs(glm_models()), cx);
            panel.threads[second].command_tx = None;
            assert_eq!(labels(panel, cx), vec!["GLM-5.3", "GLM-5.3 Flash"]);
            panel.add_thread(cx);
            assert_eq!(
                labels(panel, cx),
                vec!["GLM-5.3", "GLM-5.3 Flash"],
                "同じ接続の新しいタブは GLM の在庫"
            );
            panel.active = second;
        });
        // 自分のログインへ戻す: GLM で立てたスレッドにも GLM のモデルを出さない。
        cx.update(|_window, cx| {
            settings::set_agent_connection(cx, "claude", None).expect("書ける")
        });
        panel.update(cx, |panel, cx| {
            assert_eq!(
                labels(panel, cx),
                vec!["Opus", "Fable"],
                "前の接続のセッションの広告ではなく、今の鍵の在庫"
            );
            assert_eq!(panel.active_connection_name(cx), None);
        });
        let _ = std::fs::remove_file(path);
    }

    /// 接続ごとの在庫（issue #38 H3）× モデルのピルのメニュー: メニューを開くとログインを確かめ直すが、
    /// 同じログインなら在庫は消えない。接続を替えれば前の接続のモデルを出さず、戻せば元の在庫・
    /// エージェントのピルに接続の名前が付く。
    #[gpui::test]
    fn the_model_menu_follows_the_connection(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "necoder_agent_menu_connection_{}_{}.json",
            std::process::id(),
            now_unix_ms()
        ));
        std::fs::write(
            &path,
            r#"{"onboarded":true,"agent_prewarm":false,"connections":{"glm":{"name":"GLM",
                "preset":"zai-coding-plan","protocol":"anthropic",
                "base_url":"https://api.z.ai/api/anthropic"}}}"#,
        )
        .unwrap();
        cx.update(|cx| settings::init(Some(path.clone()), None, cx));
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let menu_models = |panel: &AgentPanel, cx: &App| -> Vec<String> {
            panel
                .selector_choices(Selector::Model, cx)
                .into_iter()
                .map(|choice| choice.label.to_string())
                .collect()
        };
        // モデルのピルを押し直す（閉じていれば開く・開いていれば閉じてから開く）。
        let reopen_model_menu = |panel: &mut AgentPanel, cx: &mut Context<AgentPanel>| {
            panel.open_menu = None;
            panel.toggle_menu(Selector::Model, cx);
            assert_eq!(panel.open_menu, Some(Selector::Model));
        };
        panel.update(cx, |panel, cx| {
            // 自分のログインのタブ（セッションはまだ無い）。メニューを開いて確かめたログインで控える。
            reopen_model_menu(panel, cx);
            let active = panel.active;
            panel.on_event(
                active,
                AgentEvent::Configs(vec![config(
                    ConfigCategory::Model,
                    "opus",
                    &[("opus", "Opus"), ("fable", "Fable")],
                )]),
                cx,
            );
            reopen_model_menu(panel, cx);
            assert_eq!(menu_models(panel, cx), vec!["Opus", "Fable"]);
            assert_eq!(panel.active_connection_name(cx), None);
        });
        cx.update(|_window, cx| {
            settings::set_agent_connection(cx, "claude", Some("glm")).expect("書ける")
        });
        panel.update(cx, |panel, cx| {
            reopen_model_menu(panel, cx);
            assert!(
                menu_models(panel, cx).is_empty(),
                "メニューにも別の接続のモデルを出さない"
            );
            assert_eq!(
                panel.active_connection_name(cx).as_deref(),
                Some("GLM"),
                "エージェントのピルに接続の名前"
            );
        });
        cx.update(|_window, cx| {
            settings::set_agent_connection(cx, "claude", None).expect("書ける")
        });
        panel.update(cx, |panel, cx| {
            assert_eq!(
                menu_models(panel, cx),
                vec!["Opus", "Fable"],
                "戻せば元の在庫"
            );
        });
        let _ = std::fs::remove_file(path);
    }

    /// 広告に無い value_id は**当てずっぽうで近い物を選ばず**、エージェントの current を採る。
    /// 別 agent の語彙が残っている場合と、まだ何も選んでいない場合の両方がこの経路。
    #[gpui::test]
    fn unoffered_value_id_falls_back_to_advertised_current(cx: &mut gpui::TestAppContext) {
        let path = init_test_settings(cx, "configs-unoffered");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            // 別 vendor の綴りが載っている状態（agent を跨いだ直後など）。
            panel.threads[active].model = "gpt-5.6-sol".into();
            panel.on_event(
                active,
                AgentEvent::Configs(vec![config(
                    ConfigCategory::Model,
                    "fable",
                    &[("opus", "Opus"), ("fable", "Fable")],
                )]),
                cx,
            );
            assert_eq!(
                panel.threads[active].model.as_ref(),
                "fable",
                "提供されない選択は広告 current を採る（似た名前を勝手に選ばない）"
            );

            // 未選択（空）も同じ経路。
            panel.threads[active].model = SharedString::default();
            panel.on_event(
                active,
                AgentEvent::Configs(vec![config(
                    ConfigCategory::Model,
                    "opus",
                    &[("opus", "Opus"), ("fable", "Fable")],
                )]),
                cx,
            );
            assert_eq!(panel.threads[active].model.as_ref(), "opus");
        });
        let _ = std::fs::remove_file(path);
    }

    /// 起動直後（＝セッション未起動で広告がまだ無い）でも、前回使っていたモデル名がピルに出る。
    ///
    /// 0.1.14 の実害の回帰テスト: 復元を sticky だけで決めるようにした結果、ピルで一度も
    /// モデルを選んでいないユーザーは**最初の送信まで「—」**になっていた（送ればセッションが
    /// 立って広告が届き、そこで初めて名前が出る）。sticky が空のときだけ DB の記録へ落ちる。
    #[gpui::test]
    fn restored_thread_shows_last_used_model_before_advertisement(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "restore-model");
        let db_path = std::env::temp_dir().join(format!(
            "necoder_agent_restore_model_{}_{}.db",
            std::process::id(),
            now_unix_ms()
        ));
        let storage = storage::Storage::open(&db_path).expect("DB を開ける");
        storage
            .upsert_thread(
                "restored-1",
                "設計メモ",
                0,
                "",
                None,
                Some("Claude Code"),
                Some("opus[1m]"),
                0,
                0,
            )
            .expect("スレッド行を書ける");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            panel.set_storage(storage, cx);
            let thread = &panel.threads[panel.active];
            assert_eq!(thread.agent.as_ref(), "Claude Code");
            assert_eq!(
                thread.model.as_ref(),
                "opus[1m]",
                "sticky が無ければ DB の記録を採る（広告前でも空にしない）"
            );
            // 広告がまだ無いので表示名には引けない＝value_id をそのまま出す（捏造しない）。
            assert_eq!(
                panel.selector_label(Selector::Model, cx).as_ref(),
                "opus[1m]"
            );
            // 新規タブも同じ agent なら直前タブの値で開く（開くたびに「—」へ戻らない）。
            panel.add_thread(cx);
            assert_eq!(panel.threads[panel.active].model.as_ref(), "opus[1m]");
        });
        let _ = std::fs::remove_file(settings_path);
        let _ = std::fs::remove_file(db_path);
    }

    /// スレッドのミュートは再起動をまたいで残る（O12）。以前は DB に置き場が無く、起動のたびに
    /// 黙って解除されていた（鳴らしたくないスレッドが翌朝また鳴る）。
    /// 開いたままのタブでも、見ていない間に終わったら未確認になる（UI-SPEC §8）。以前は「アクティブな
    /// タブ＝見ている」と決めつけていて、裏のプロジェクトで開いたままのタブの完了が記録されなかった。
    #[gpui::test]
    fn a_turn_that_ends_off_screen_stays_unread_even_on_the_open_tab(
        cx: &mut gpui::TestAppContext,
    ) {
        let settings_path = init_test_settings(cx, "unread-open-tab");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            panel.threads[active].muted = true; // 完了音を鳴らさない
            let end_turn = |panel: &mut AgentPanel, cx: &mut Context<AgentPanel>| {
                panel.threads[active].running = true;
                panel.on_event(
                    active,
                    AgentEvent::TurnEnded {
                        reason: TurnEnd::Completed,
                    },
                    cx,
                );
            };

            // 画面に出ていない（隠したパネル・裏のプロジェクト）。
            panel.window_active = true;
            panel.last_rendered_at = None;
            end_turn(panel, cx);
            assert_eq!(
                panel.threads[active].activity(),
                ThreadActivity::Done { interrupted: false }
            );

            // 別のアプリを見ている。
            panel.threads[active].done = None;
            panel.window_active = false;
            panel.last_rendered_at = Some(std::time::Instant::now());
            end_turn(panel, cx);
            assert_eq!(
                panel.threads[active].activity(),
                ThreadActivity::Done { interrupted: false }
            );

            // 目の前で終わった。
            panel.threads[active].done = None;
            panel.window_active = true;
            panel.last_rendered_at = Some(std::time::Instant::now());
            end_turn(panel, cx);
            assert_eq!(panel.threads[active].activity(), ThreadActivity::Idle);
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// 素通りでは未確認を消さず、留まったら消す。狙って開いたら即座に消す。
    #[gpui::test]
    fn passing_through_a_tab_keeps_it_unread_but_staying_or_opening_clears_it(
        cx: &mut gpui::TestAppContext,
    ) {
        let settings_path = init_test_settings(cx, "unread-dwell");
        let (panel, vcx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let done = ThreadActivity::Done { interrupted: false };
        vcx.update(|window, _cx| window.activate_window());
        vcx.run_until_parked();
        panel.update(vcx, |panel, cx| {
            panel.new_thread(cx);
            panel.new_thread(cx);
            panel.new_thread(cx);
            panel.switch_thread(0, cx);
            for index in 1..4 {
                panel.threads[index].done = Some(TurnEnd::Completed);
            }
            panel.window_active = true;
            panel.last_rendered_at = Some(std::time::Instant::now());

            // ⌃Tab で 1 を通り過ぎて 2 へ。
            panel.switch_thread(1, cx);
            panel.note_thread_on_screen(true, cx);
            assert_eq!(
                panel.threads[1].activity(),
                done,
                "切り替えただけでは消えない"
            );
            panel.switch_thread(2, cx);
            panel.note_thread_on_screen(true, cx);
        });
        vcx.executor().advance_clock(VIEW_DWELL * 2);
        vcx.run_until_parked();
        panel.update(vcx, |panel, cx| {
            assert_eq!(
                panel.threads[1].activity(),
                done,
                "素通りのタブは未確認のまま"
            );
            assert_eq!(
                panel.threads[2].activity(),
                ThreadActivity::Idle,
                "留まったら消える"
            );

            // 狙って開く = 待たずに消える。
            panel.focus_thread(3, cx);
            assert_eq!(panel.threads[3].activity(), ThreadActivity::Idle);
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// あなた待ちは見ても消えない（答えるまで残る）。
    #[gpui::test]
    fn viewing_a_waiting_thread_does_not_clear_it(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "viewed-waiting");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            panel.debug_ask_question(cx);
            let active = panel.active;
            panel.threads[active].done = Some(TurnEnd::Completed);
            panel.mark_thread_viewed(active, cx);
            assert_eq!(panel.threads[active].activity(), ThreadActivity::Blocked);
            assert_eq!(
                panel.attention_counts(),
                AttentionCounts {
                    waiting: 1,
                    unread: 0,
                    working: 0
                }
            );
        });
        let _ = std::fs::remove_file(settings_path);
    }

    #[gpui::test]
    fn an_unread_mark_survives_a_restart_until_the_thread_is_viewed(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "unread-restart");
        let db_path = std::env::temp_dir().join(format!(
            "necoder_agent_unread_restart_{}_{}.db",
            std::process::id(),
            now_unix_ms()
        ));
        let storage = storage::Storage::open(&db_path).expect("DB を開ける");
        storage
            .upsert_thread(
                "unread-1",
                "裏で終わったスレッド",
                0,
                "",
                None,
                Some("Claude Code"),
                None,
                0,
                0,
            )
            .expect("スレッド行を書ける");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            panel.set_storage(storage.clone(), cx);
            let active = panel.active;
            panel.threads[active].muted = true;
            panel.threads[active].running = true;
            panel.last_rendered_at = None; // 見ていない
            panel.on_event(
                active,
                AgentEvent::TurnEnded {
                    reason: TurnEnd::Interrupted,
                },
                cx,
            );
        });
        assert_eq!(
            storage.load_unseen_threads().expect("読める"),
            vec![("unread-1".to_string(), true)]
        );

        let restarted = cx.new(|cx| AgentPanel::new(Theme::dark(), cx));
        restarted.update(cx, |panel, cx| {
            panel.set_storage(storage.clone(), cx);
            let active = panel.active;
            assert_eq!(
                panel.threads[active].activity(),
                ThreadActivity::Done { interrupted: true },
                "未確認が再起動で消えた"
            );
            panel.mark_thread_viewed(active, cx);
        });
        assert!(storage.load_unseen_threads().expect("読める").is_empty());
        let _ = std::fs::remove_file(settings_path);
        let _ = std::fs::remove_file(db_path);
    }

    #[gpui::test]
    fn thread_mute_survives_a_restart(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "mute-restart");
        let db_path = std::env::temp_dir().join(format!(
            "necoder_agent_mute_restart_{}_{}.db",
            std::process::id(),
            now_unix_ms()
        ));
        let storage = storage::Storage::open(&db_path).expect("DB を開ける");
        storage
            .upsert_thread(
                "muted-1",
                "うるさいスレッド",
                0,
                "",
                None,
                Some("Claude Code"),
                None,
                0,
                0,
            )
            .expect("スレッド行を書ける");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            panel.set_storage(storage.clone(), cx);
            let index = panel.active;
            assert!(!panel.threads[index].muted);
            panel.toggle_thread_mute(index, cx);
            assert!(panel.threads[index].muted);
        });

        // 再起動 = 同じ DB を別のパネルが読み直す。
        let restarted = cx.new(|cx| AgentPanel::new(Theme::dark(), cx));
        restarted.update(cx, |panel, cx| {
            panel.set_storage(storage.clone(), cx);
            let index = panel.active;
            assert_eq!(panel.threads[index].id, "muted-1");
            assert!(panel.threads[index].muted, "ミュートが再起動で解除された");
            assert!(panel.statuses()[index].muted, "herd の 🔕 表示にも載る");
            // 解除も残る。
            panel.toggle_thread_mute(index, cx);
        });
        assert!(storage.load_muted_threads().expect("読める").is_empty());
        let _ = std::fs::remove_file(settings_path);
        let _ = std::fs::remove_file(db_path);
    }

    /// 入力欄（composer）にフォーカスがある状態の Esc で、走行中のターンが止まる。
    ///
    /// 実害の回帰テスト: 既定 keymap は `Editor` 文脈の `escape` を `editor::Cancel` に割り当てて
    /// おり、GPUI は action listener を呼ぶ前に伝播を止める。`EditorView::cancel` は複数選択が
    /// 無ければ**何もしない**が、伝播だけは止めていた＝パネル root の Esc（中断）に一生届かず、
    /// 停止ボタンでしか止められなかった。キー配送そのものを通して確かめる。
    #[gpui::test]
    fn escape_in_composer_interrupts_the_running_turn(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "escape-cancel");
        cx.update(|cx| {
            let bindings = keymap_core::load_bindings(keymap_core::DEFAULT_KEYMAP_JSON, cx)
                .expect("既定 keymap がロードできる");
            cx.bind_keys(bindings);
        });

        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update_in(cx, |panel, window, cx| {
            panel.focus_composer(window, cx);
            // 送信路の無い走行中ターン（セッションが落ちた後と同じ形）。中断はローカルで畳まれる。
            panel.threads[panel.active].running = true;
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();

        cx.simulate_keystrokes("escape");
        assert!(
            !panel.read_with(cx, |panel, _cx| panel.threads[panel.active].running),
            "composer にフォーカスがあっても Esc でターンが止まる"
        );

        let _ = std::fs::remove_file(settings_path);
    }

    /// タブの × / ⌘W で閉じたスレッドは、台帳でもアーカイブされて次回起動に戻ってこない。
    ///
    /// 0.1.15 までの実害の回帰テスト: 閉じる実処理（`remove_thread`）が台帳を触らず、
    /// アーカイブしていたのは `close_thread`（編隊セルの × と workspace 側 ⌘W）だけだった＝
    /// タブの × で閉じたスレッドが再起動のたび全部復活していた。逆に ⌘⇧T で戻した分は
    /// アーカイブが解除されないと次回起動で黙って消える。
    #[gpui::test]
    fn closed_thread_tab_stays_closed_across_restart(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "close-thread-archive");
        let db_path = std::env::temp_dir().join(format!(
            "necoder_agent_close_archive_{}_{}.db",
            std::process::id(),
            now_unix_ms()
        ));
        let storage = storage::Storage::open(&db_path).expect("DB を開ける");
        for (id, name) in [("keep-1", "残すスレッド"), ("close-1", "閉じるスレッド")] {
            storage
                .upsert_thread(id, name, 0, "", None, Some("Claude Code"), None, 0, 0)
                .expect("スレッド行を書ける");
        }
        let live_ids = |storage: &storage::Storage| {
            let mut ids = storage
                .load_threads()
                .expect("一覧を読める")
                .into_iter()
                .map(|row| row.0)
                .collect::<Vec<_>>();
            ids.sort();
            ids
        };

        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            panel.set_storage(storage.clone(), cx);
            let index = panel
                .threads
                .iter()
                .position(|thread| thread.id == "close-1")
                .expect("復元されている");
            panel.remove_thread(index, cx); // タブの × と同じ経路
        });
        assert_eq!(
            live_ids(&storage),
            vec!["keep-1".to_string()],
            "閉じたスレッドは次回起動の復元対象から外れる"
        );

        panel.update(cx, |panel, cx| panel.restore_closed_thread(cx)); // ⌘⇧T
        assert_eq!(
            live_ids(&storage),
            vec!["close-1".to_string(), "keep-1".to_string()],
            "戻したスレッドは次回起動でも戻る"
        );

        let _ = std::fs::remove_file(settings_path);
        let _ = std::fs::remove_file(db_path);
    }

    /// 先張り（Zed の「先に繋いでから描く」）の対象判定。狙うのは**人が見ている 1 枚**だけで、
    /// 宛先未定・設定 off・もう繋がっている・この宛先で試行済み・Fleet の Task セルでは狙わない
    /// （画面に並べただけでエージェントのプロセスが N 本立つのを避ける）。
    #[gpui::test]
    fn prewarm_targets_only_the_visible_thread(cx: &mut gpui::TestAppContext) {
        let path = init_test_settings(cx, "prewarm-target");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            // 宛先（cwd）が決まるまでは起動しようがない。
            assert_eq!(panel.prewarm_target(cx), None);
            panel.set_destination(
                "necoder".into(),
                None,
                LocalHost::shared(),
                Some(std::env::temp_dir()),
                cx,
            );
            let active_id = panel.threads[panel.active].id.clone();
            assert_eq!(
                panel.prewarm_target(cx).as_deref(),
                Some(active_id.as_str())
            );

            // もう繋がっているタブは狙わない。
            let (command_tx, _command_rx) = futures::channel::mpsc::unbounded();
            panel.threads[panel.active].command_tx = Some(command_tx);
            assert_eq!(panel.prewarm_target(cx), None);
            panel.threads[panel.active].command_tx = None;

            // 一度試したら連打しない（落ちた後の立て直しは composer 直上の「再開」が担当）。
            panel.prewarmed.insert(active_id.clone());
            assert_eq!(panel.prewarm_target(cx), None);
            panel.prewarmed.remove(&active_id);

            // Fleet の Task セル。
            panel.prewarm_allowed = false;
            assert_eq!(panel.prewarm_target(cx), None);
            panel.prewarm_allowed = true;

            // 見ていないプロジェクトのパネル（起動時にレールの数だけ立てない）。
            panel.set_on_screen(false, cx);
            assert_eq!(panel.prewarm_target(cx), None);
            let generation = panel.prewarm_gen;
            panel.set_on_screen(true, cx);
            assert_ne!(panel.prewarm_gen, generation, "見え始めたら予約する");
            assert_eq!(
                panel.prewarm_target(cx).as_deref(),
                Some(active_id.as_str())
            );

            // 設定で off にできる（idle メモリを優先したい人向け。既定は on）。
            settings::set_user_value(cx, "agent_prewarm", serde_json::Value::Bool(false))
                .expect("設定を保存できる");
            assert_eq!(panel.prewarm_target(cx), None);
            settings::set_user_value(cx, "agent_prewarm", serde_json::Value::Bool(true))
                .expect("設定を保存できる");
            assert_eq!(
                panel.prewarm_target(cx).as_deref(),
                Some(active_id.as_str())
            );
        });
        let _ = std::fs::remove_file(path);
    }

    /// 使わないにしているエージェントの先張りは起こす前に断られる。その時に試行の印を残すと、設定で
    /// オンにしても見ているタブは張り直されず、最初に送るまでピル（モデル等）が空のままになる
    /// （2026-10-21・更新で全部オフに戻り、オンにし直しても一覧が出なかった）。断られたら印を残さず、
    /// 設定が変わったら張り直しを予約する。
    #[gpui::test]
    fn turning_an_agent_on_prewarms_the_visible_thread(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "necoder_agent_prewarm_after_enable_{}_{}.json",
            std::process::id(),
            now_unix_ms()
        ));
        std::fs::write(
            &path,
            r#"{"onboarded":true,"default_agent":"DeepSeek Harness","enabled_agents":[],
                "agent_servers":{"dsh":{"name":"DeepSeek Harness",
                                        "command":"definitely-not-dsh-acp","args":["--stdio"]}}}"#,
        )
        .expect("設定を書ける");
        cx.update(|cx| settings::init(Some(path.clone()), None, cx));
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let active_id = panel.update(cx, |panel, cx| {
            panel.set_destination(
                "necoder".into(),
                None,
                LocalHost::shared(),
                Some(std::env::temp_dir()),
                cx,
            );
            let active_id = panel.threads[panel.active].id.clone();
            panel.threads[panel.active].agent = "DeepSeek Harness".into();
            // オフのまま先張りを試す（再起動直後・更新で全部オフに戻った直後と同じ）。
            panel.prewarm_thread(&active_id, cx);
            assert!(panel.threads[panel.active].command_tx.is_none());
            assert!(
                !panel.prewarmed.contains(&active_id),
                "断られた先張りは試行の印を残さない"
            );
            assert_eq!(
                panel.prewarm_target(cx).as_deref(),
                Some(active_id.as_str()),
                "オンにすれば張り直せる"
            );
            active_id
        });
        let generation = panel.update(cx, |panel, _cx| panel.prewarm_gen);
        // 設定 › エージェントでオンにする。設定の observer が張り直しを予約する。
        cx.update(|_window, cx| {
            settings::set_user_value(cx, "enabled_agents", serde_json::json!(["dsh"]))
                .expect("書ける")
        });
        panel.update(cx, |panel, cx| {
            assert_ne!(
                panel.prewarm_gen, generation,
                "オンにしたら見ているタブの先張りを予約する"
            );
            // オンにした後の先張りは本当にセッションを立てる。立ったら 1 回きりの印が付く（立った後の
            // 失敗＝コマンドが見つからない等は背景で起き、連打しない側の規律に入る）。
            panel.prewarm_thread(&active_id, cx);
            assert!(panel.threads[panel.active].command_tx.is_some());
            assert!(panel.prewarmed.contains(&active_id));
        });
        let _ = std::fs::remove_file(path);
    }

    /// 先張りしたまま **1 度も使っていない** セッションは 2 本までしか抱えない（見ただけのタブの
    /// 分までエージェントを常駐させない。未送信のセッションでも実測 ~16MB ある）。使ったもの・
    /// 実行中・承認待ちは畳まない。畳んだ跡は `session_serial = 0` で、切断バナーを出さない。
    #[gpui::test]
    fn idle_prewarmed_sessions_are_capped(cx: &mut gpui::TestAppContext) {
        let path = init_test_settings(cx, "prewarm-cap");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            while panel.threads.len() < 4 {
                panel.add_thread(cx);
            }
            let mut keep_alive = Vec::new();
            for index in 0..4 {
                let id = panel.threads[index].id.clone();
                let (command_tx, command_rx) = futures::channel::mpsc::unbounded();
                keep_alive.push(command_rx);
                let thread = &mut panel.threads[index];
                thread.command_tx = Some(command_tx);
                thread.session_serial = index as u64 + 1;
                thread.session_used = index == 0; // 1 本目だけ送信済み
                panel.prewarm_order.push(id);
            }
            panel.retire_idle_prewarms();

            assert!(
                panel.threads[0].command_tx.is_some(),
                "使ったセッションは畳まない（会話の文脈が乗っている）"
            );
            assert!(
                panel.threads[1].command_tx.is_none(),
                "未使用で最も古い 1 本を畳む"
            );
            assert!(panel.threads[2].command_tx.is_some());
            assert!(panel.threads[3].command_tx.is_some());
            assert_eq!(
                panel.threads[1].session_serial, 0,
                "意図して畳んだ印。ポンプ終了の後始末が切断バナーを出さない"
            );
            assert!(!panel.threads[1].session_lost);
            assert!(
                !panel.prewarmed.contains(&panel.threads[1].id),
                "戻ってきたらまた張れる"
            );
        });
        let _ = std::fs::remove_file(path);
    }

    /// 広告は **agent 固有でスレッド非依存**なので在庫として使い回す: セッションがまだ無いタブでも
    /// モデルが表示名で出て**押して選べる**。逆に、先張りでセッションが立っただけでは Agent ピルを
    /// 固定しない（固定するのは会話が始まってから）。agent を替えたら前のプロセスは畳む。
    #[gpui::test]
    fn advertisement_stock_feeds_tabs_without_a_session(cx: &mut gpui::TestAppContext) {
        let path = init_test_settings(cx, "advertisement-stock");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            panel.on_event(
                active,
                AgentEvent::Configs(vec![config(
                    ConfigCategory::Model,
                    "opus[1m]",
                    &[("opus", "Opus"), ("opus[1m]", "Opus (1M context)")],
                )]),
                cx,
            );
            panel.on_event(
                active,
                AgentEvent::Modes {
                    modes: vec![("default".to_string(), "Always Ask".to_string())],
                    current: "default".to_string(),
                },
                cx,
            );

            // 新しいタブはセッションを持たない。それでも同じ agent の在庫から選択肢が出る。
            panel.add_thread(cx);
            let fresh = panel.active;
            assert!(
                panel.threads[fresh].configs.is_empty(),
                "このタブ自身はまだ広告を受け取っていない"
            );
            assert_eq!(panel.selector_choices(Selector::Model, cx).len(), 2);
            assert_eq!(panel.selector_choices(Selector::Mode, cx).len(), 1);
            assert_eq!(
                panel.selector_label(Selector::Model, cx).as_ref(),
                "Opus (1M context)",
                "在庫から表示名まで引ける"
            );

            // 先張りでセッションが立っただけ＝まだ会話していない → Agent は選べる。
            let (command_tx, _command_rx) = futures::channel::mpsc::unbounded();
            panel.threads[fresh].command_tx = Some(command_tx);
            assert!(!panel.agent_selector_locked());

            // agent を替えたら前の agent のプロセスと広告は畳む（送信路 drop でプロセスも落ちる）。
            panel.select_option(Selector::Agent, "Codex".into(), cx);
            let thread = &panel.threads[panel.active];
            assert_eq!(thread.agent.as_ref(), "Codex");
            assert!(thread.command_tx.is_none(), "前の agent のセッションは畳む");
            assert!(thread.acp_session_id.is_none());
            assert!(
                panel.selector_choices(Selector::Model, cx).is_empty(),
                "Codex の広告はまだ無い＝捏造しない"
            );

            // 会話が始まったら Agent は固定（同じ transcript に別 AI の文脈を混ぜない）。
            panel.threads[panel.active]
                .entries
                .push(Entry::User("こんにちは".into()));
            assert!(panel.agent_selector_locked());
        });
        let _ = std::fs::remove_file(path);
    }

    /// エージェントを替えた後に前のセッションが送ってくる知らせは、今のスレッドに届けない。
    /// 2026-11-02: Claude の先張りが立ち上がる途中で Codex へ替えたスレッドに、Claude の会話 ID と
    /// モデル「opus」が残り、送ったターンが「起動直後に終了しました（終了コード 0）」で閉じた。
    #[gpui::test]
    fn a_replaced_session_cannot_touch_the_thread(cx: &mut gpui::TestAppContext) {
        let path = init_test_settings(cx, "replaced-session");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            let thread_id = panel.threads[active].id.clone();
            // Claude の先張り（通し番号 7）が立ち上がる途中で Codex へ替える。
            let (claude_tx, _claude_rx) = futures::channel::mpsc::unbounded();
            panel.threads[active].command_tx = Some(claude_tx);
            panel.threads[active].session_serial = 7;
            panel.select_option(Selector::Agent, "Codex".into(), cx);
            assert_eq!(
                panel.threads[active].session_serial, 0,
                "前のセッションの番号を外す"
            );
            // Codex のセッション（通し番号 8）で送ったターンが走っている。
            let (codex_tx, _codex_rx) = futures::channel::mpsc::unbounded();
            panel.threads[active].command_tx = Some(codex_tx);
            panel.threads[active].session_serial = 8;
            panel.threads[active]
                .entries
                .push(Entry::User("カルテに要る前提は？".into()));
            panel.threads[active].running = true;
            let entries_before = panel.threads[active].entries.len();

            // 前の Claude のプロセスが、落ちるまでの間に送ってくる知らせ。
            for event in [
                AgentEvent::SessionStarted {
                    session_id: "claude-session".into(),
                    resumed: false,
                    resumable: true,
                    steerable: true,
                },
                AgentEvent::Configs(vec![config(
                    ConfigCategory::Model,
                    "opus",
                    &[("opus", "Opus")],
                )]),
                AgentEvent::Failed("エージェントが起動直後に終了しました（終了コード 0）".into()),
            ] {
                panel.deliver_session_event(&thread_id, 7, event, cx);
            }
            let thread = &panel.threads[active];
            assert!(
                thread.acp_session_id.is_none(),
                "Claude の会話 ID を持たない"
            );
            assert!(thread.configs.is_empty(), "Claude のモデル一覧を持たない");
            assert!(thread.running, "前のプロセスの失敗で今のターンを閉じない");
            assert_eq!(
                thread.entries.len(),
                entries_before,
                "transcript に何も足さない"
            );

            // 今のセッション（Codex）の知らせは届く。
            panel.deliver_session_event(
                &thread_id,
                8,
                AgentEvent::Configs(vec![config(
                    ConfigCategory::Model,
                    "gpt-6.1-sol",
                    &[("gpt-6.1-sol", "6.1 Sol")],
                )]),
                cx,
            );
            assert_eq!(panel.threads[active].configs.len(), 1);
        });
        let _ = std::fs::remove_file(path);
    }

    /// 広告が届く前は候補を捏造しない＝メニューは空。ピルは押せない（死んだクリック先を作らない）。
    #[gpui::test]
    fn selectors_are_empty_before_advertisement(cx: &mut gpui::TestAppContext) {
        let path = init_test_settings(cx, "no-advertisement");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            assert!(panel.selector_choices(Selector::Model, cx).is_empty());
            assert!(panel.selector_choices(Selector::Effort, cx).is_empty());
            assert!(panel.selector_choices(Selector::Mode, cx).is_empty());
            // 未選択なので記号を出す（古いモデル名を騙って出さない）。
            assert_eq!(
                panel.selector_label(Selector::Model, cx).as_ref(),
                SELECTOR_UNSET
            );
            // Agent だけは接続前でも選べる（認証済み一覧から作る）。
            assert!(!panel.selector_choices(Selector::Agent, cx).is_empty());
            panel.toggle_menu(Selector::Model, cx);
            assert_eq!(panel.open_menu, Some(Selector::Model));
        });
        let _ = std::fs::remove_file(path);
    }

    /// モデル・思考量の外の設定（Fast mode 等）は、前にエージェントへ合わせた値をその agent の記憶
    /// （`agent_config_defaults.<agent>.<config_id>`）から次のスレッドに載せ、セッションを開いた直後に
    /// 合わせる（[`acp_client::SessionPreferences::options`]）。区分の鍵（model / effort / mode）とは混ぜない。
    #[gpui::test]
    fn remembered_options_ride_on_the_next_thread(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "necoder_agent_remembered_options_{}_{}.json",
            std::process::id(),
            now_unix_ms()
        ));
        std::fs::write(
            &path,
            r#"{"onboarded":true,"agent_prewarm":false,
                "agent_config_defaults":{"claude":{"model":"opus","fast":"true"}}}"#,
        )
        .expect("設定を書ける");
        cx.update(|cx| settings::init(Some(path.clone()), None, cx));
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            panel.add_thread(cx);
            let fresh = &panel.threads[panel.active];
            assert_eq!(fresh.options.get("fast").map(String::as_str), Some("true"));
            assert!(!fresh.options.contains_key("model"), "区分の鍵は混ぜない");
            assert_eq!(fresh.model.as_ref(), "opus");
        });
        let _ = std::fs::remove_file(path);
    }

    /// O16: 使わないと決めたエージェントはエージェントの選択肢に出さない。いまのスレッドの値だけは
    /// 消さない（選び直すまで持つ）。ログイン済みかは環境しだいなので、全部を外して確かめる。
    #[gpui::test]
    fn disabled_agents_leave_the_agent_choices(cx: &mut gpui::TestAppContext) {
        let path = init_test_settings(cx, "disabled-agents");
        cx.update(|cx| {
            settings::set_user_value(cx, "enabled_agents", serde_json::json!([])).expect("書ける")
        });
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let current = panel.selector_value(Selector::Agent);
            let choices = panel.selector_choices(Selector::Agent, cx);
            assert_eq!(
                choices
                    .iter()
                    .map(|choice| choice.value.clone())
                    .collect::<Vec<_>>(),
                vec![current],
                "外したものは出さず、いまの値だけ残す"
            );
        });
        let _ = std::fs::remove_file(path);
    }

    /// H1: settings.json で足したエージェントは、ピルの選択肢・既定のエージェント・ピルの記憶（id で）・
    /// 使用量の鍵（その設定の env で）に、組み込みと同じ道で乗る。起動は書いたコマンドをそのまま組む
    /// （ACP の initialize → session/new は acp_client の偽エージェントの試験で確かめる）。
    #[gpui::test]
    fn a_custom_agent_is_chosen_like_a_builtin(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "necoder_agent_custom_{}_{}.json",
            std::process::id(),
            now_unix_ms()
        ));
        std::fs::write(
            &path,
            r#"{"onboarded":true,"agent_prewarm":false,"default_agent":"DeepSeek Harness",
                "enabled_agents":["dsh"],
                "agent_config_defaults":{"dsh":{"model":"deepseek-v4"}},
                "agent_servers":{"dsh":{"name":"DeepSeek Harness","command":"definitely-not-dsh-acp",
                                        "args":["--stdio"],"env":{"DEEPSEEK_API_KEY":"secret"}}}}"#,
        )
        .expect("設定を書ける");
        cx.update(|cx| settings::init(Some(path.clone()), None, cx));
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            assert_eq!(
                panel.threads[active].agent.as_ref(),
                "DeepSeek Harness",
                "足したエージェントも既定にできる"
            );
            assert_eq!(
                panel.threads[active].model.as_ref(),
                "deepseek-v4",
                "ピルの記憶は id（dsh）で引く"
            );
            assert!(panel
                .selector_choices(Selector::Agent, cx)
                .iter()
                .any(|choice| choice.value.as_ref() == "DeepSeek Harness"));
            let agent = settings::agent_by_label(cx, "DeepSeek Harness").expect("一覧に在る");
            let command = agent
                .resolve_command_on(
                    host::LocalHost::shared().as_ref(),
                    std::env::temp_dir(),
                    agent_server_override(agent.id(), cx).as_ref(),
                    None,
                )
                .expect("手元は探索に失敗しない")
                .expect("足した物は必ず組める");
            assert!(command.path.ends_with("definitely-not-dsh-acp"));
            assert_eq!(command.args, vec!["--stdio".to_string()]);
            assert_eq!(
                command.env.get("DEEPSEEK_API_KEY").map(String::as_str),
                Some("secret")
            );
            // 使用量の鍵も同じ設定の env から作る（組み込みと同じく、認証の env が違えば別の鍵）。
            let key = panel.prospective_usage_key(active, cx);
            assert_ne!(
                key,
                usage::UsageKey::local("DeepSeek Harness"),
                "設定の env を鍵に含める"
            );
        });
        let _ = std::fs::remove_file(path);
    }

    /// 足したエージェントを起動できない理由は言葉にして出す（型のまま acp_client から届く）。
    /// それ以外の失敗（SSH が切れて探せない等）は従来どおり「探せません: 原因」。
    #[test]
    fn launch_problems_are_put_into_words() {
        let needs_node = anyhow::Error::new(acp_client::LaunchError::NeedsNode);
        assert_eq!(
            launch_error_text(&needs_node),
            i18n::t!("agent.err_launch_needs_node")
        );
        // uv が無い機械では「uv が要る」と案内する（necoder は入れない・H2-c）。
        let needs_uv = anyhow::Error::new(acp_client::LaunchError::NeedsUv);
        assert_eq!(
            launch_error_text(&needs_uv),
            i18n::t!("agent.err_launch_needs_uv")
        );
        let missing = anyhow::Error::new(acp_client::LaunchError::NotInRegistry {
            id: "pi-acp".to_string(),
        });
        assert!(launch_error_text(&missing).contains("pi-acp"));
        let lookup = anyhow::anyhow!("ssh が切れた");
        assert!(launch_error_text(&lookup).contains("ssh が切れた"));
        let mismatch = anyhow::Error::new(acp_client::LaunchError::Deploy(
            acp_client::deploy::DeployError::ChecksumMismatch {
                expected: "aa".to_string(),
                actual: "bb".to_string(),
            },
        ));
        let text = launch_error_text(&mismatch);
        assert!(text.contains("aa") && text.contains("bb"), "{text}");
        // 置いた後の知らせ: 手元の古い版で起こした・検証の値が無かった。
        let notes = deploy_notes(&acp_client::DeployOutcome {
            version: "0.8.0".to_string(),
            verified: false,
            fallback_from: Some("0.9.0".to_string()),
        });
        assert_eq!(notes.len(), 2);
        assert!(notes[0].contains("0.9.0") && notes[0].contains("0.8.0"));
        assert_eq!(
            deploy_notes(&acp_client::DeployOutcome {
                version: "0.9.0".to_string(),
                verified: true,
                fallback_from: None,
            }),
            vec![i18n::t!("agent.deploy_verified")],
            "照合したことも 1 行出す"
        );
    }

    /// 起動してすぐ落ちるエージェント（stderr に理由を書いて exit 1）: 理由（stderr の末尾）は
    /// カードに出し、transcript（保存される側）には終わり方だけを残して stderr を入れない。渡した鍵は
    /// 伏せる。手元のエージェントなので SSH とは言わない。本物のプロセスを起こす（プロンプトは送らない）。
    #[cfg(unix)]
    #[gpui::test]
    fn an_agent_that_exits_at_startup_shows_why(cx: &mut gpui::TestAppContext) {
        let root = std::env::temp_dir().join(format!(
            "necoder_agent_exit_{}_{}",
            std::process::id(),
            now_unix_ms()
        ));
        std::fs::create_dir_all(&root).expect("作業フォルダを作れる");
        let settings_path = root.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"onboarded":true,"agent_prewarm":false,"agent_auto_name":false,"sound_done":"off",
                "default_agent":"Broken Agent","enabled_agents":["broken"],
                "agent_servers":{"broken":{"name":"Broken Agent","command":"/bin/sh",
                  "args":["-c","echo 'booting the fake agent' >&2; echo \"error: BROKEN_API_KEY=$BROKEN_API_KEY is invalid\" >&2; exit 1"],
                  "env":{"BROKEN_API_KEY":"secret-0123456789"}}}}"#,
        )
        .expect("設定を書ける");
        cx.update(|cx| settings::init(Some(settings_path.clone()), None, cx));
        // 本物のプロセスの終わりを待つ（背景の I/O は実時間で進む）。
        cx.executor().allow_parking();
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            panel.dest_cwd = Some(root.clone());
            let active = panel.active;
            assert_eq!(panel.threads[active].agent.as_ref(), "Broken Agent");
            panel.resume_session(active, cx);
        });
        let mut settled = false;
        for _ in 0..200 {
            cx.run_until_parked();
            settled = panel.read_with(cx, |panel, _| {
                let thread = &panel.threads[panel.active];
                thread.startup_exit.is_some() && thread.session_lost
            });
            if settled {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert!(settled, "起動してすぐ終わったことが画面に届く");
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            let thread = &panel.threads[active];
            let exited = thread.startup_exit.clone().expect("カードに出す");
            assert_eq!(exited.code, Some(1));
            assert_eq!(
                exited.stderr,
                vec![
                    "booting the fake agent".to_string(),
                    "error: BROKEN_API_KEY=•••• is invalid".to_string()
                ],
                "渡した鍵は伏せる"
            );
            let saved: Vec<String> = thread
                .entries
                .iter()
                .filter_map(|entry| match entry {
                    Entry::Agent(text) => Some(text.to_string()),
                    _ => None,
                })
                .collect();
            let failure = saved.last().expect("失敗の 1 行を残す");
            assert!(
                failure.contains(&exit_status_text(&exited)),
                "終わり方を残す: {failure}"
            );
            assert!(
                saved.iter().all(|text| !text.contains("invalid")
                    && !text.contains("booting")
                    && !text.contains("secret-0123456789")),
                "transcript（保存される側）に stderr を入れない: {saved:?}"
            );
            assert!(panel.render_exit_card(cx).is_some(), "カードを出す");
            assert!(
                panel.render_session_banner(cx).is_none(),
                "カードが出ている間はバナーを重ねない"
            );
            // 手元のエージェントなので SSH とは言わない（閉じた後のバナーも・ターン中に切れた時の 1 行も）。
            panel.dismiss_exit_card(active, cx);
            assert!(panel.render_session_banner(cx).is_some());
            assert!(!panel.session_lost_banner_text().contains("SSH"));
            assert!(!panel.session_lost_reason().contains("SSH"));
        });
        std::fs::remove_dir_all(&root).ok();
    }

    /// Modes も同じ規律で mode_id 一本。新規タブは直前タブの権限モードを引き継ぐ。
    #[gpui::test]
    fn mode_uses_ids_and_new_tab_inherits(cx: &mut gpui::TestAppContext) {
        let path = init_test_settings(cx, "modes");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            panel.threads[active].permission_mode = "acceptEdits".into();
            let modes = vec![
                ("default".to_string(), "Always Ask".to_string()),
                ("acceptEdits".to_string(), "Accept Edits".to_string()),
            ];
            panel.on_event(
                active,
                AgentEvent::Modes {
                    modes,
                    current: "default".to_string(),
                },
                cx,
            );
            let thread = &panel.threads[active];
            assert_eq!(
                thread.permission_mode.as_ref(),
                "acceptEdits",
                "選択したモードを保つ（広告 current では上書きしない）"
            );
            assert_eq!(thread.current_mode_id.as_ref(), "acceptEdits");
            assert_eq!(
                panel.selector_label(Selector::Mode, cx).as_ref(),
                "Accept Edits"
            );

            // 新規タブは直前タブのモードを引き継ぐ。
            panel.add_thread(cx);
            assert_eq!(
                panel.threads[panel.active].permission_mode.as_ref(),
                "acceptEdits",
                "新規タブは前タブの権限モードを引き継ぐ"
            );

            // 提供されない mode_id は広告 current を採る。
            let active = panel.active;
            panel.threads[active].permission_mode = "plan".into();
            panel.on_event(
                active,
                AgentEvent::Modes {
                    modes: vec![
                        ("default".to_string(), "Always Ask".to_string()),
                        ("acceptEdits".to_string(), "Accept Edits".to_string()),
                    ],
                    current: "default".to_string(),
                },
                cx,
            );
            assert_eq!(
                panel.threads[active].permission_mode.as_ref(),
                "default",
                "提供されないモードは広告 current へフォールバック"
            );
        });
        let _ = std::fs::remove_file(path);
    }

    /// O16: 権限の既定が「聞かずに進める」なら、ピルの記憶の無いスレッドは広告の中の「聞かない」
    /// モードで始める（エージェントへも合わせに行く）。記憶があればそちらが勝ち、「聞かない」モードを
    /// 持たないエージェントはエージェントの既定のまま。
    #[gpui::test]
    fn bypass_by_default_starts_in_the_advertised_bypass_mode(cx: &mut gpui::TestAppContext) {
        let path = init_test_settings(cx, "bypass-default");
        cx.update(|cx| settings::set_permission_default(cx, "bypass").expect("書ける"));
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let claude_modes = || {
            vec![
                ("default".to_string(), "Always Ask".to_string()),
                ("acceptEdits".to_string(), "Accept Edits".to_string()),
                (
                    "bypassPermissions".to_string(),
                    "Bypass Permissions".to_string(),
                ),
            ]
        };
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            assert!(
                panel.threads[active].permission_mode.is_empty(),
                "ピルの記憶は無い"
            );
            let (command_tx, mut command_rx) = mpsc::unbounded::<SessionCommand>();
            panel.threads[active].command_tx = Some(command_tx);
            panel.on_event(
                active,
                AgentEvent::Modes {
                    modes: claude_modes(),
                    current: "default".to_string(),
                },
                cx,
            );
            assert_eq!(
                panel.threads[active].permission_mode.as_ref(),
                "bypassPermissions"
            );
            match command_rx.try_recv() {
                Ok(SessionCommand::SetMode(mode)) => assert_eq!(mode, "bypassPermissions"),
                other => panic!("モードを合わせに行っていない: {other:?}"),
            }

            // ピルで選んだモード（記憶）が勝つ。
            panel.add_thread(cx);
            let remembered = panel.active;
            panel.threads[remembered].permission_mode = "acceptEdits".into();
            panel.on_event(
                remembered,
                AgentEvent::Modes {
                    modes: claude_modes(),
                    current: "default".to_string(),
                },
                cx,
            );
            assert_eq!(
                panel.threads[remembered].permission_mode.as_ref(),
                "acceptEdits"
            );

            // 「聞かない」モードを持たないエージェントは既定のまま。
            panel.add_thread(cx);
            let plain = panel.active;
            panel.threads[plain].permission_mode = SharedString::default();
            panel.on_event(
                plain,
                AgentEvent::Modes {
                    modes: vec![
                        ("build".to_string(), "Build".to_string()),
                        ("plan".to_string(), "Plan".to_string()),
                    ],
                    current: "build".to_string(),
                },
                cx,
            );
            assert_eq!(panel.threads[plain].permission_mode.as_ref(), "build");
        });
        assert!(is_bypass_mode("yolo") && is_bypass_mode("full-access"));
        assert!(!is_bypass_mode("auto-edit") && !is_bypass_mode("default"));
        let _ = std::fs::remove_file(path);
    }

    /// sticky は **agent ごと**（§8 の default_agent とは別レイヤ）。ある agent で選んだ value_id は
    /// 別 agent へ漏れず、agent を切り替えると各自の最後の選択で開き直す。持っていなければ白紙。
    #[gpui::test]
    fn sticky_defaults_are_per_agent(cx: &mut gpui::TestAppContext) {
        let path = init_test_settings(cx, "per-agent-sticky");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            // 既定 agent（Claude Code）で選ぶ → その agent の id にだけ紐づいて永続化。
            panel.select_option(Selector::Model, "opus".into(), cx);
            panel.select_option(Selector::Effort, "xhigh".into(), cx);
            let defaults = settings::get(cx).agent_config_defaults;
            assert_eq!(defaults["claude"]["model"], "opus");
            assert_eq!(defaults["claude"]["effort"], "xhigh");
            assert!(!defaults.contains_key("codex"), "他 agent には書かない");

            // Codex へ切替 → Claude の value_id を持ち込まず白紙で開く（別 vendor の語彙は無効）。
            panel.select_option(Selector::Agent, "Codex".into(), cx);
            assert_eq!(panel.threads[panel.active].agent.as_ref(), "Codex");
            assert!(
                panel.threads[panel.active].model.is_empty(),
                "Codex の選択はまだ無い＝広告 current に従う"
            );

            // Codex で選ぶ → Codex にだけ紐づき、Claude 側は不変。
            panel.select_option(Selector::Model, "gpt-5.6-sol".into(), cx);
            let defaults = settings::get(cx).agent_config_defaults;
            assert_eq!(defaults["codex"]["model"], "gpt-5.6-sol");
            assert_eq!(
                defaults["claude"]["model"], "opus",
                "Codex の選択は Claude の sticky を汚さない"
            );

            // Claude へ戻す → Claude の sticky（opus / xhigh）で開き直す。
            panel.select_option(Selector::Agent, "Claude Code".into(), cx);
            assert_eq!(panel.threads[panel.active].model.as_ref(), "opus");
            assert_eq!(panel.threads[panel.active].effort.as_ref(), "xhigh");

            // §8: グローバル既定 default_agent はピル操作で動かない。
            assert_eq!(
                settings::get(cx).default_agent,
                "",
                "ピル操作で書かれない（自動のまま）"
            );
        });
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn mascot_atlases_decode_from_embedded_bytes() {
        // 回帰テスト: マスコットは埋め込みバイトからデコードできる（実行時にビルド機の
        // パスを読まない）こと。フレーム分割もアトラス定義どおりであること。
        let atlases = MascotAtlases::load();
        for (name, image, frame_count) in [
            ("idle", &atlases.idle, 1),
            ("doze", &atlases.doze, 15),
            ("typing", &atlases.typing, 15),
            ("think", &atlases.think, 15),
            ("celebrate", &atlases.celebrate, 15),
            ("plead", &atlases.plead, 15),
            ("worry", &atlases.worry, 15),
        ] {
            assert_eq!(image.frame_count(), frame_count, "{name} のフレーム数");
            let size = image.size(0);
            assert!(size.width.0 > 0 && size.height.0 > 0, "{name} が空画像");
        }
    }

    /// transcript のリンク（M12-17）。**解決できたものだけ**を下線にする規律の回帰テスト。
    /// 期待値は実スレッド 2,734 ターンの実測（JOURNAL 2026-09-16）から採った形をそのまま使う。
    #[gpui::test]
    fn transcript_links_only_cover_what_resolves(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "transcript-links");
        let root = std::env::temp_dir().join(format!(
            "necoder_links_{}_{}",
            std::process::id(),
            now_unix_ms()
        ));
        for relative in [
            "crates/agent_panel/src/agent_panel.rs",
            "crates/explorer/src/lib.rs",
            "crates/git_ui/src/lib.rs",
            "docs/ROADMAP.md",
            "target/debug/build.log",
        ] {
            let path = root.join(relative);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("テスト用ディレクトリを作れない");
            }
            std::fs::write(&path, "test").expect("テスト用ファイルを書けない");
        }
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            panel.set_destination(
                "necoder".into(),
                None,
                LocalHost::shared(),
                Some(root.clone()),
                cx,
            );
            // 索引が届く前は、裸のファイル名は解決できない（絶対パスと URL は届く前から効く）。
            assert!(panel
                .transcript_links("agent_panel.rs を直した", &[])
                .is_empty());

            // @mention と同じ一覧（gitignore 済みの target/ は入らない）。
            panel.set_context_files(
                vec![
                    "crates/agent_panel/src/agent_panel.rs".into(),
                    "crates/explorer/src/lib.rs".into(),
                    "crates/git_ui/src/lib.rs".into(),
                    "docs/ROADMAP.md".into(),
                ],
                cx,
            );

            // ① 裸のファイル名 + 行番号 = 実測で最多の形。索引で一意に当たるので開ける。
            let text = "agent_panel.rs:42 を直した";
            let links = panel.transcript_links(text, &[]);
            assert_eq!(links.len(), 1, "{links:?}");
            assert_eq!(&text[links[0].range.clone()], "agent_panel.rs:42");
            assert_eq!(
                links[0].destination,
                LinkDestination::File {
                    path: root.join("crates/agent_panel/src/agent_panel.rs"),
                    line: Some(42),
                    column: None,
                }
            );

            // ② 同名が複数ある（`lib.rs` は 2 つ）= どれとも決められないのでリンクにしない。
            assert!(panel.transcript_links("lib.rs を見て", &[]).is_empty());

            // ③ 誤爆の常連（バージョン番号・秒数・`ja/en` のような並記）。
            assert!(panel
                .transcript_links("0.5 倍で v0.1.17 を出す。ja/en 両方に書く", &[])
                .is_empty());

            // ④ 索引に無くてもディスクにあれば開ける（生成物・gitignore 済みの救済）。
            let links = panel.transcript_links("target/debug/build.log を見て", &[]);
            assert_eq!(links.len(), 1, "{links:?}");
            assert_eq!(
                links[0].destination,
                LinkDestination::File {
                    path: root.join("target/debug/build.log"),
                    line: None,
                    column: None,
                }
            );

            // ⑤ 実在しないパスは下線にしない（死んだリンクを作らない）。
            assert!(panel
                .transcript_links("docs/NOPE.md は無い", &[])
                .is_empty());

            // ⑥ markdown リンク（実測 163 件の引用形式）。本文に出ない dest から行き先を取る。
            let absolute = root.join("docs/ROADMAP.md");
            let source = format!("[ROADMAP.md]({}:157) を見て", absolute.display());
            let blocks = markdown::parse(&source);
            let Some(markdown::Block::Paragraph { text, spans }) = blocks.first() else {
                panic!("段落が来ていない: {blocks:?}");
            };
            let links = panel.transcript_links(text, spans);
            assert_eq!(links.len(), 1, "{links:?}");
            assert_eq!(&text[links[0].range.clone()], "ROADMAP.md");
            assert_eq!(
                links[0].destination,
                LinkDestination::File {
                    path: absolute,
                    line: Some(157),
                    column: None,
                }
            );

            // ⑦ URL はブラウザ行き（実在確認の対象外）。
            let links = panel.transcript_links("詳細は https://necoder.com/docs を参照", &[]);
            assert_eq!(links.len(), 1, "{links:?}");
            assert_eq!(
                links[0].destination,
                LinkDestination::Url("https://necoder.com/docs".into())
            );
        });
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_file(settings_path);
    }

    /// 窓の中のトースト（`PanelEvent::TurnEnded` の summary）は終わり方で言い分ける。起動に失敗した
    /// スレッドにも「完了」と出していた（#38 の追加エージェントで目立った）。
    #[gpui::test]
    fn the_turn_toast_says_how_the_turn_ended(cx: &mut gpui::TestAppContext) {
        let settings_path = std::env::temp_dir().join(format!(
            "necoder_agent_turn_toast_{}_{}.json",
            std::process::id(),
            now_unix_ms()
        ));
        // 終わった後に AI で名前・要約を付けに行かない（テストで本物のエージェントを起こさない）。
        std::fs::write(
            &settings_path,
            r#"{"onboarded":true,"agent_auto_name":false,"tier2_summaries":false}"#,
        )
        .expect("テスト用の設定を書ける");
        cx.update(|cx| settings::init(Some(settings_path.clone()), None, cx));
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let seen = Rc::new(RefCell::new(Vec::new()));
        let recorder = seen.clone();
        cx.update(|_window, cx| {
            cx.subscribe(&panel, move |_panel, event: &PanelEvent, _cx| {
                if let PanelEvent::TurnEnded {
                    summary, outcome, ..
                } = event
                {
                    recorder.borrow_mut().push((*outcome, summary.to_string()));
                }
            })
            .detach();
        });
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            for ending in [
                AgentEvent::TurnEnded {
                    reason: TurnEnd::Completed,
                },
                AgentEvent::TurnEnded {
                    reason: TurnEnd::Interrupted,
                },
                AgentEvent::Failed("agent exited right after starting".into()),
            ] {
                panel.on_event(active, AgentEvent::TurnStarted, cx);
                panel.on_event(active, ending, cx);
            }
        });
        cx.run_until_parked();
        let head = |key: &str| i18n::t!(key, "elapsed" => "").trim().to_string();
        let seen = seen.borrow();
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert_eq!(seen[0].0, TurnOutcome::Completed);
        assert!(seen[0].1.starts_with(&head("agent.done")), "{seen:?}");
        assert_eq!(seen[1].0, TurnOutcome::Interrupted);
        assert!(
            seen[1].1.starts_with(&head("agent.turn_interrupted")),
            "{seen:?}"
        );
        assert_eq!(seen[2].0, TurnOutcome::Failed);
        assert!(
            seen[2].1.starts_with(&head("agent.turn_failed")),
            "{seen:?}"
        );
        if let Err(error) = std::fs::remove_file(settings_path) {
            eprintln!("テスト用の設定を消せない: {error}");
        }
    }

    /// クリック → イベント。行/桁は**1 始まりのまま**上へ渡す（0 始まりへの変換は workspace）。
    #[gpui::test]
    fn activating_a_link_emits_the_open_request(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "link-activate");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let seen = Rc::new(RefCell::new(Vec::new()));
        let recorder = seen.clone();
        cx.update(|_window, cx| {
            cx.subscribe(&panel, move |_panel, event: &PanelEvent, _cx| match event {
                PanelEvent::OpenPathRequest { path, line, column } => recorder
                    .borrow_mut()
                    .push(format!("path {} {line:?} {column:?}", path.display())),
                PanelEvent::OpenUrlRequest { url } => {
                    recorder.borrow_mut().push(format!("url {url}"))
                }
                _ => {}
            })
            .detach();
        });
        panel.update(cx, |panel, cx| {
            panel.activate_link(
                LinkDestination::File {
                    path: PathBuf::from("/tmp/a.rs"),
                    line: Some(42),
                    column: Some(7),
                },
                cx,
            );
            panel.activate_link(LinkDestination::Url("https://necoder.com".into()), cx);
        });
        cx.run_until_parked();
        assert_eq!(
            seen.borrow().as_slice(),
            ["path /tmp/a.rs Some(42) Some(7)", "url https://necoder.com"]
        );
        let _ = std::fs::remove_file(settings_path);
    }
    /// リンクの右クリックメニュー: ローカルのファイルは Finder / 既定のアプリ / コピーを並べ、
    /// 相対パスはプロジェクトの中だけ。URL は開くとコピーだけ。コピーはクリップボードへ書く。
    #[gpui::test]
    fn link_menu_lists_actions_and_copies(cx: &mut gpui::TestAppContext) {
        use link_menu::LinkMenuAction;
        let settings_path = init_test_settings(cx, "link-menu");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let root = PathBuf::from("/tmp/necoder-link-menu");
        let inside = LinkDestination::File {
            path: root.join("mockups/history-lr.html"),
            line: None,
            column: None,
        };
        let outside = LinkDestination::File {
            path: PathBuf::from("/etc/hosts"),
            line: None,
            column: None,
        };
        let url = LinkDestination::Url("https://necoder.com".into());
        panel.update(cx, |panel, cx| {
            panel.dest_cwd = Some(root.clone());
            assert_eq!(
                panel.link_menu_actions(&inside),
                [
                    LinkMenuAction::Open,
                    LinkMenuAction::Reveal,
                    LinkMenuAction::OpenWithDefaultApp,
                    LinkMenuAction::CopyPath,
                    LinkMenuAction::CopyRelativePath,
                ]
            );
            assert!(
                !panel
                    .link_menu_actions(&outside)
                    .contains(&LinkMenuAction::CopyRelativePath),
                "プロジェクトの外に相対パスは無い"
            );
            assert_eq!(
                panel.link_menu_actions(&url),
                [LinkMenuAction::Open, LinkMenuAction::CopyPath]
            );
            panel.run_link_menu_action(inside.clone(), LinkMenuAction::CopyRelativePath, cx);
        });
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some("mockups/history-lr.html".to_string())
        );
        panel.update(cx, |panel, cx| {
            panel.run_link_menu_action(url.clone(), LinkMenuAction::CopyPath, cx);
            assert!(panel.link_menu.is_none(), "実行したら閉じる");
        });
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some("https://necoder.com".to_string())
        );
        let _ = std::fs::remove_file(settings_path);
    }

    /// セッション id のコピー: セッションがあれば全文を写す。セッションがまだ無いスレッドでは何も写さない。
    #[gpui::test]
    fn copying_the_session_id_needs_a_session(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "copy_session_id");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            assert!(!panel.copy_thread_session_id(active, cx));
        });
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some("before".to_string())
        );
        let session_id = "0f6c2a1e-1111-4a5b-9c8d-123456789abc";
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            panel.threads[active].acp_session_id = Some(session_id.into());
            assert!(panel.copy_thread_session_id(active, cx));
        });
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some(session_id.to_string())
        );
        let _ = std::fs::remove_file(settings_path);
    }

    /// 回帰: ストリーミング中、直近の問いがまだ見えている間に transcript が上下へ揺れない
    /// （2026-09-17）。`scroll_to_end` 直後の `logical_scroll_top` は末尾の番兵値（= 項目数）で、
    /// これを読んだ固定プロンプトが「問いは上に隠れた」と誤判定して 1 フレームおきに出没し、
    /// transcript の上端ごと本文が 31.5px 往復していた。描画前（= 番兵のまま）の判定を直接見る。
    #[gpui::test]
    fn streaming_does_not_toggle_pinned_prompt(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "stream_pinned_jitter");
        let (panel, cx) = cx.add_window_view(|_window, cx| {
            let mut panel = AgentPanel::new(Theme::dark(), cx);
            if let Some(thread) = panel.threads.get_mut(panel.active) {
                thread.entries.push(Entry::User("質問です".into()));
                thread.running = true;
            }
            panel.reset_transcript_list(true);
            panel
        });
        // アクティブなウィンドウでだけタイプライタが動く（実機と同じ経路を通す）。
        cx.update(|window, _cx| window.activate_window());
        cx.run_until_parked();
        for step in 0..4 {
            panel.update(cx, |panel, cx| {
                let active = panel.active;
                panel.on_event(
                    active,
                    AgentEvent::AgentChunk(format!("追記 {step} です。")),
                    cx,
                );
                assert!(
                    !panel.transcript_top_item_pending(),
                    "チャンク到着は scroll 位置を番兵値へ書き換えない（追従は FollowMode::Tail）"
                );
                assert!(
                    panel.render_pinned_prompt(cx).is_none(),
                    "問いが見えている間、チャンク到着の描画で固定プロンプトを出さない"
                );
            });
            cx.run_until_parked();
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(40));
        }
        // 「最新へ」などで末尾へ飛んだ直後（番兵値）も、レイアウト前は直前の実値で判定する。
        panel.update(cx, |panel, cx| {
            panel.transcript_list.scroll_to_end();
            assert!(panel.transcript_top_item_pending());
            assert_eq!(panel.transcript_top_item(), 0);
            assert!(panel.render_pinned_prompt(cx).is_none());
            cx.notify();
        });
        cx.run_until_parked();
        panel.update(cx, |panel, _cx| {
            assert!(
                !panel.transcript_top_item_pending(),
                "prepaint 後は実値へ戻る"
            );
        });
        let _ = std::fs::remove_file(settings_path);
    }
    /// 回帰: 末尾追従中、過去の行は**上へしか動かない**（2026-09-17）。以前は ①生成中だけ自動展開して
    /// いた思考ブロックが本文への切替で畳まれ、その行数ぶん下へ跳ねる ②表の区切り行が揃った瞬間に
    /// 段落 2 行 → 表ヘッダ 1 行へ再解釈されて 6px 下がる、の 2 つがあった。実イベント経路で流して
    /// 直前エントリの y が一度も増えないことを見る。
    #[gpui::test]
    fn streaming_never_pushes_earlier_lines_down(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "stream_monotonic");
        let (panel, cx) = cx.add_window_view(|_window, cx| {
            let mut panel = AgentPanel::new(Theme::dark(), cx);
            if let Some(thread) = panel.threads.get_mut(panel.active) {
                for index in 0..30 {
                    thread.entries.push(Entry::Agent(
                        format!("本文 {index} 行目\n\n二段落目 {index} です。").into(),
                    ));
                }
                thread.entries.push(Entry::User("質問です".into()));
                thread.running = true;
            }
            panel.reset_transcript_list(true);
            panel
        });
        cx.update(|window, _cx| window.activate_window());
        cx.simulate_resize(gpui::size(px(420.), px(800.)));
        cx.run_until_parked();
        let mut events: Vec<AgentEvent> = (0..8)
            .map(|step| AgentEvent::ThoughtChunk(format!("考え中 {step} の思考です。\n")))
            .collect();
        let message =
            "結果です。\n\n| 項目 | 値 |\n|---|---|\n| 幅 | 420 |\n| 高さ | 800 |\n\n以上です。";
        let characters: Vec<char> = message.chars().collect();
        events.extend(
            characters
                .chunks(2)
                .map(|chunk| AgentEvent::AgentChunk(chunk.iter().collect())),
        );
        let mut previous: Option<Pixels> = None;
        for event in events {
            let label = format!("{event:?}");
            panel.update(cx, |panel, cx| {
                let active = panel.active;
                panel.on_event(active, event, cx);
            });
            cx.run_until_parked();
            let current = panel.update(cx, |panel, _cx| {
                panel
                    .transcript_regions
                    .borrow()
                    .iter()
                    .filter(|region| region.id.item == 30)
                    .find_map(|region| region.bounds.get())
                    .map(|bounds| bounds.origin.y)
            });
            if let (Some(before), Some(now)) = (previous, current) {
                assert!(
                    now <= before,
                    "{label} で問いの行が下へ動いた: {before} -> {now}"
                );
            }
            previous = current.or(previous);
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(40));
        }
        assert!(previous.is_some(), "問いの行が一度は描かれている");
        let _ = std::fs::remove_file(settings_path);
    }

    #[test]
    fn partial_table_delimiter_is_held_back_until_newline() {
        let held =
            |text: &str| hold_back_partial_table_delimiter(text.to_string().into()).to_string();
        assert_eq!(held("| 項目 | 値 |\n|--"), "| 項目 | 値 |\n");
        assert_eq!(held("| 項目 | 値 |\n|---|---|"), "| 項目 | 値 |\n");
        // 改行が届けば表として確定するのでそのまま渡す。
        assert_eq!(
            held("| 項目 | 値 |\n|---|---|\n"),
            "| 項目 | 値 |\n|---|---|\n"
        );
        // 表のヘッダに続かない `--` や通常の文は触らない。
        assert_eq!(held("本文です\n--"), "本文です\n--");
        assert_eq!(held("| 項目 | 値 |\n| 幅"), "| 項目 | 値 |\n| 幅");
        assert_eq!(held("|--"), "|--");
    }

    #[test]
    fn live_thought_preview_shows_the_tail_being_written() {
        assert_eq!(
            thought_live_preview("一行目\n二行目を書いている\n").as_ref(),
            "二行目を書いている"
        );
        let long_line = "あ".repeat(100);
        let preview = thought_live_preview(&long_line);
        assert_eq!(preview.chars().count(), 65);
        assert!(preview.starts_with('…'));
        assert_eq!(thought_live_preview("").as_ref(), "");
    }

    // ── O2: エージェントの会話名 ──

    /// エージェントの会話名は既定名のスレッドに当たり、以後その agent には自前の命名を走らせない。
    /// 人が改名したスレッドは上書きしない。null（名前を消した）は今の名前を保つ。
    #[gpui::test]
    fn agent_title_names_the_thread_unless_a_human_renamed_it(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "agent_title");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let index = panel.active;
            assert!(is_placeholder_name(&panel.threads[index].name));
            assert!(panel.needs_own_auto_name(&panel.threads[index]));

            panel.on_event(
                index,
                AgentEvent::TitleChanged(Some("ログイン\n修正".into())),
                cx,
            );
            assert_eq!(panel.threads[index].name.as_ref(), "ログイン 修正");
            assert!(
                !panel.needs_own_auto_name(&panel.threads[index]),
                "名前が付いた＝自前の命名は要らない"
            );
            // 同じ agent の別スレッド（まだ既定名）でも、この agent は自分で名付けると分かった。
            panel.add_thread(cx);
            let fresh = panel.active;
            assert!(is_placeholder_name(&panel.threads[fresh].name));
            assert!(
                !panel.needs_own_auto_name(&panel.threads[fresh]),
                "会話名を送ってくる agent には claude -p を走らせない"
            );

            // null は今の名前を保つ。
            panel.on_event(index, AgentEvent::TitleChanged(None), cx);
            assert_eq!(panel.threads[index].name.as_ref(), "ログイン 修正");

            // 人が改名したら、その後に届いた会話名では上書きしない。
            let theme = panel.theme.clone();
            let color = panel.threads[index].color;
            let editor = cx.new(|cx| {
                let mut editor = EditorView::plain(theme, color, true, cx);
                editor.set_plain_text("自分で付けた名前", cx);
                editor
            });
            panel.renaming = Some((index, editor));
            panel.confirm_rename(cx);
            panel.on_event(
                index,
                AgentEvent::TitleChanged(Some("エージェントの名前".into())),
                cx,
            );
            assert_eq!(panel.threads[index].name.as_ref(), "自分で付けた名前");
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// 手動改名の印は DB に残り、再起動（パネルの作り直し + 復元）後も会話名で上書きされない。
    /// 印の無いスレッドは復元後も会話名を受け取る。
    #[gpui::test]
    fn a_human_rename_survives_restart(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "agent_title_restart");
        let db_path = std::env::temp_dir().join(format!(
            "necoder_agent_title_restart_{}_{}.db",
            std::process::id(),
            now_unix_ms()
        ));
        let storage = storage::Storage::open(&db_path).expect("DB を開ける");
        for (id, name) in [("renamed-1", "手で付けた名前"), ("auto-1", "設計の相談")] {
            storage
                .upsert_thread(id, name, 0, "", None, Some("Claude Code"), None, 0, 0)
                .expect("スレッド行を書ける");
        }
        storage
            .set_thread_name_custom("renamed-1", true)
            .expect("印を書ける");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            panel.set_storage(storage.clone(), cx);
            let renamed = panel
                .thread_index_by_id("renamed-1")
                .expect("手動改名のスレッドが復元される");
            let auto = panel
                .thread_index_by_id("auto-1")
                .expect("もう 1 本も復元される");
            assert!(panel.threads[renamed].name_is_custom);
            assert!(!panel.threads[auto].name_is_custom);
            for index in [renamed, auto] {
                panel.on_event(index, AgentEvent::TitleChanged(Some("会話名".into())), cx);
            }
            assert_eq!(panel.threads[renamed].name.as_ref(), "手で付けた名前");
            assert_eq!(panel.threads[auto].name.as_ref(), "会話名");
        });
        let names: Vec<(String, String)> = storage
            .load_threads()
            .expect("一覧を読める")
            .into_iter()
            .map(|row| (row.0, row.1))
            .collect();
        assert!(
            names.contains(&("auto-1".to_string(), "会話名".to_string())),
            "会話名は保存される: {names:?}"
        );
        let _ = std::fs::remove_file(settings_path);
        let _ = std::fs::remove_file(db_path);
    }

    // ── O2: composer の `/` 補完 ──

    fn slash(name: &str, description: &str, hint: Option<&str>) -> acp_client::SlashCommand {
        acp_client::SlashCommand {
            name: name.into(),
            description: description.into(),
            hint: hint.map(str::to_string),
        }
    }

    /// 行頭の `/` の後ろ・空白の前だけが絞り込み語。`/name ` まで入れば引数待ち。
    /// 複数行・IME 変換中・行頭でない `/` は対象外。
    #[test]
    fn slash_input_reads_the_leading_command_word() {
        assert_eq!(
            slash_input("/", true, false),
            SlashInput::Query(String::new())
        );
        assert_eq!(
            slash_input("/co", true, false),
            SlashInput::Query("co".into())
        );
        assert_eq!(
            slash_input("/review ", true, false),
            SlashInput::AwaitingArgs("review".into())
        );
        assert_eq!(
            slash_input("/review 認証", true, false),
            SlashInput::Inactive
        );
        assert_eq!(
            slash_input("/co", false, false),
            SlashInput::Inactive,
            "複数行"
        );
        assert_eq!(
            slash_input("/こ", true, true),
            SlashInput::Inactive,
            "IME 変換中"
        );
        assert_eq!(slash_input("see /co", true, false), SlashInput::Inactive);
        assert_eq!(slash_input("", true, false), SlashInput::Inactive);
    }

    /// あいまい一致（⌘P と同じ採点）の高い順、同点はエージェントの並び。当たらない物は出さない。
    #[test]
    fn slash_matches_rank_by_fuzzy_score_then_agent_order() {
        let commands = vec![
            slash("review-commit", "Review a commit", Some("commit sha")),
            slash("compact", "Compact", None),
            slash("mcp:github:pr", "Open a PR", None),
            slash("context", "Context usage", None),
        ];
        let names = |query: &str| -> Vec<&str> {
            slash_matches(&commands, query)
                .into_iter()
                .map(|index| commands[index].name.as_str())
                .collect()
        };
        assert_eq!(names("co"), vec!["compact", "context", "review-commit"]);
        assert_eq!(names("pr"), vec!["mcp:github:pr"]);
        assert_eq!(
            names(""),
            vec!["review-commit", "compact", "mcp:github:pr", "context"],
            "空の絞り込み語は広告された順のまま全部"
        );
        assert!(names("zz").is_empty());
        assert_eq!(slash_insertion("compact"), "/compact ");
        assert_eq!(
            slash_insertion("$lint-fix"),
            "$lint-fix ",
            "Codex の skill は $ で呼ぶ"
        );
    }

    #[test]
    fn fork_command_takes_an_optional_tab_name() {
        assert_eq!(fork_command("/fork"), Some(None));
        assert_eq!(fork_command("/fork   "), Some(None));
        assert_eq!(fork_command("/fork 別案"), Some(Some("別案")));
        assert_eq!(fork_command("/forkme"), None);
        assert_eq!(fork_command("/fork 別案\nB で試して"), None);
        assert_eq!(fork_command("/compact"), None);
        assert_eq!(fork_command("fork"), None);
    }

    #[test]
    fn a_leading_path_is_not_a_slash_command() {
        assert!(is_slash_command("/compact"));
        assert!(is_slash_command("/review 認証まわり"));
        assert!(is_slash_command("/mcp:github:pr 12"));
        assert!(!is_slash_command("/Users/me/a.rs を見て"));
        assert!(!is_slash_command("/"));
        assert!(!is_slash_command("compact"));
    }

    /// O16: `.necoder/recipes/*.md` は `/` 補完に `necoder:<名前>` で出て、選ぶと本文が入る（送らない）。
    #[gpui::test]
    fn recipes_show_up_in_slash_completion_and_insert_their_text(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "recipes");
        let root =
            std::env::temp_dir().join(format!("necoder_recipe_panel_{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(root.join(".necoder/recipes")).expect("作れる");
        std::fs::write(
            root.join(".necoder/recipes/review.md"),
            "# 変更を読んで指摘\n差分を読み、問題を挙げて。",
        )
        .expect("書ける");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update_in(cx, |panel, window, cx| {
            panel.set_destination(
                "project".into(),
                None,
                LocalHost::shared(),
                Some(root.clone()),
                cx,
            );
            panel.focus_composer(window, cx);
        });
        cx.run_until_parked();
        panel.update_in(cx, |panel, _window, cx| {
            panel.composer.update(cx, |composer, cx| {
                composer.set_plain_text("/necoder:rev", cx)
            });
        });
        cx.run_until_parked();
        let items = panel.read_with(cx, |panel, _cx| {
            panel
                .slash_popup_items()
                .into_iter()
                .map(|index| panel.slash_commands()[index].clone())
                .collect::<Vec<_>>()
        });
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].name, "necoder:review");
        assert_eq!(items[0].description, "変更を読んで指摘");
        panel.update_in(cx, |panel, _window, cx| {
            let index = panel.slash_popup_items()[0];
            panel.accept_slash_command(index, cx);
        });
        assert_eq!(
            panel.read_with(cx, |panel, cx| panel.composer.read(cx).plain_text()),
            "差分を読み、問題を挙げて。"
        );
        std::fs::remove_dir_all(&root).ok();
        std::fs::remove_file(settings_path).ok();
    }

    /// 実際のキー配送（既定 keymap の Editor 文脈）で: ↑↓ で選び、Enter / Tab で `/name ` を入れる。
    /// Esc は補完だけを閉じ、走行中のターンは止めない（閉じた後の Esc は従来どおり中断）。
    /// IME 変換中は開かない。
    #[gpui::test]
    fn slash_popup_keys_choose_and_insert_a_command(cx: &mut gpui::TestAppContext) {
        use gpui::EntityInputHandler as _;
        let settings_path = init_test_settings(cx, "slash-keys");
        cx.update(|cx| {
            let bindings = keymap_core::load_bindings(keymap_core::DEFAULT_KEYMAP_JSON, cx)
                .expect("既定 keymap がロードできる");
            cx.bind_keys(bindings);
        });
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let set_text = |cx: &mut gpui::VisualTestContext, text: &'static str| {
            panel.update_in(cx, |panel, _window, cx| {
                panel
                    .composer
                    .update(cx, |composer, cx| composer.set_plain_text(text, cx));
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        };
        let composer_text = |cx: &mut gpui::VisualTestContext| {
            panel.read_with(cx, |panel, cx| panel.composer.read(cx).plain_text())
        };
        panel.update_in(cx, |panel, window, cx| {
            let active = panel.active;
            panel.on_event(
                active,
                AgentEvent::Commands(vec![
                    slash("compact", "Compact", None),
                    slash("context", "Context usage", None),
                    slash("cost", "Cost", None),
                    slash("review", "Review", Some("instructions")),
                ]),
                cx,
            );
            panel.focus_composer(window, cx);
        });
        set_text(cx, "/co");
        let names = |cx: &mut gpui::VisualTestContext| -> Vec<String> {
            panel.read_with(cx, |panel, _cx| {
                panel
                    .slash_popup_items()
                    .into_iter()
                    .map(|index| panel.slash_commands()[index].name.clone())
                    .collect()
            })
        };
        assert_eq!(names(cx), vec!["compact", "context", "cost"]);

        cx.simulate_keystrokes("down");
        cx.simulate_keystrokes("up up");
        assert_eq!(
            panel.read_with(cx, |panel, _cx| panel.slash.selected),
            2,
            "先頭で ↑ は末尾へ回る"
        );
        cx.simulate_keystrokes("down down enter");
        assert_eq!(
            composer_text(cx),
            "/context ",
            "Enter は改行ではなく候補を入れる"
        );
        assert!(names(cx).is_empty(), "入れたら閉じる");

        set_text(cx, "/rev");
        cx.simulate_keystrokes("tab");
        assert_eq!(composer_text(cx), "/review ");
        assert_eq!(
            panel.read_with(cx, |panel, _cx| panel.slash.input.clone()),
            SlashInput::AwaitingArgs("review".into()),
            "引数ヒントを出す局面"
        );

        // Esc は補完だけを閉じる（ターンは止めない）。閉じた後の Esc は従来どおり中断。
        set_text(cx, "/c");
        panel.update(cx, |panel, _cx| {
            let active = panel.active;
            panel.threads[active].running = true;
        });
        cx.simulate_keystrokes("escape");
        assert!(names(cx).is_empty(), "Esc で閉じる");
        assert!(
            panel.read_with(cx, |panel, _cx| panel.threads[panel.active].running),
            "補完を閉じる Esc でターンを止めない"
        );
        cx.simulate_keystrokes("o");
        assert!(names(cx).is_empty(), "行頭の `/` が消えるまで開き直さない");
        cx.simulate_keystrokes("escape");
        assert!(
            !panel.read_with(cx, |panel, _cx| panel.threads[panel.active].running),
            "補完が閉じていれば Esc は中断"
        );

        // IME 変換中は開かない（Enter は変換の確定＝奪わない）。
        set_text(cx, "");
        panel.update_in(cx, |panel, window, cx| {
            panel.composer.update(cx, |composer, cx| {
                composer.replace_and_mark_text_in_range(None, "/こ", None, window, cx)
            });
        });
        cx.run_until_parked();
        assert_eq!(
            panel.read_with(cx, |panel, _cx| panel.slash.input.clone()),
            SlashInput::Inactive
        );
        assert!(names(cx).is_empty());
        let _ = std::fs::remove_file(settings_path);
    }

    /// 長い下書きの末尾でも現在行だけで補完でき、置換位置は全文の byte 座標を保つ。
    #[gpui::test]
    fn mention_completion_preserves_multiline_offsets(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "mention-multiline-offsets");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        cx.run_until_parked();
        panel.update(cx, |panel, cx| {
            let prefix = "以前の説明。\n".repeat(1000);
            panel.set_context_files(vec!["src/file.rs".into()], cx);
            panel.composer.update(cx, |composer, cx| {
                composer.set_plain_text(&format!("{prefix}見て ＠ｆｉｌ"), cx);
            });
            panel.refresh_mention_state(cx);
            assert_eq!(
                panel.mention.word,
                Some((prefix.len() + "見て ".len(), "fil".into()))
            );
            assert_eq!(
                panel.mention.candidates,
                vec![SharedString::from("src/file.rs")]
            );
            panel.accept_mention(0, cx);
            assert_eq!(
                panel.composer.read(cx).plain_text(),
                format!("{prefix}見て @src/file.rs ")
            );
            // 前の行に @ が残っていても、今の行の通常文では候補を出さない。
            panel.composer.update(cx, |composer, cx| {
                composer.set_plain_text("@file\n普通の入力", cx);
            });
            panel.refresh_mention_state(cx);
            assert!(panel.mention.word.is_none());
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// composer で `@` を打つとプロジェクトのファイル候補が開き、↑↓ で選んで Enter / Tab で本文へ
    /// `@パス ` が入る。候補が開いている間の Enter は送信ではなく確定、Esc は中断ではなく候補を閉じる
    /// だけ。既定 keymap（`Editor` 文脈の enter / tab / down / escape）を通して確かめる。
    #[gpui::test]
    fn mention_popup_keys_choose_and_insert_a_file(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "mention-keys");
        cx.update(|cx| {
            let bindings = keymap_core::load_bindings(keymap_core::DEFAULT_KEYMAP_JSON, cx)
                .expect("既定 keymap がロードできる");
            cx.bind_keys(bindings);
        });
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let set_text = |cx: &mut gpui::VisualTestContext, text: &str| {
            let text = text.to_string();
            panel.update_in(cx, |panel, _window, cx| {
                panel
                    .composer
                    .update(cx, |composer, cx| composer.set_plain_text(&text, cx));
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        };
        let composer_text = |cx: &mut gpui::VisualTestContext| {
            panel.read_with(cx, |panel, cx| panel.composer.read(cx).plain_text())
        };
        let candidates = |cx: &mut gpui::VisualTestContext| -> Vec<String> {
            panel.read_with(cx, |panel, _cx| {
                if !panel.mention.open() {
                    return Vec::new();
                }
                panel
                    .mention
                    .candidates
                    .iter()
                    .map(|path| path.to_string())
                    .collect()
            })
        };
        panel.update_in(cx, |panel, window, cx| {
            panel.set_context_files(
                vec![
                    "crates/workspace/src/workspace/fleet_view.rs".into(),
                    "docs/FLEET-V2.md".into(),
                    "docs/病院AI機能 場面整理 (3).pdf".into(),
                ],
                cx,
            );
            panel.focus_composer(window, cx);
        });

        set_text(cx, "見て @fle");
        assert_eq!(
            candidates(cx),
            vec![
                "docs/FLEET-V2.md",
                "crates/workspace/src/workspace/fleet_view.rs"
            ],
            "`@` の後ろの語で候補が開く（語をそのまま含む・短いパスが先）"
        );
        cx.simulate_keystrokes("down enter");
        assert_eq!(
            composer_text(cx),
            "見て @crates/workspace/src/workspace/fleet_view.rs ",
            "Enter は送信ではなく候補を入れる"
        );
        assert!(candidates(cx).is_empty(), "入れたら閉じる");
        assert!(
            panel.read_with(cx, |panel, _cx| panel.threads[panel.active]
                .entries
                .is_empty()),
            "候補が開いている間の Enter は送信にならない"
        );

        // 日本語の直後は空白を挟み、空白を含むパスは `@"…"` で入る（Tab でも入る）。
        set_text(cx, "この@病院");
        cx.simulate_keystrokes("tab");
        assert_eq!(
            composer_text(cx),
            "この @\"docs/病院AI機能 場面整理 (3).pdf\" "
        );

        // Esc は候補を閉じるだけ（走行中のターンを止めない）。同じ `@` の続きでは開き直さない。
        set_text(cx, "@doc");
        panel.update(cx, |panel, _cx| {
            let active = panel.active;
            panel.threads[active].running = true;
        });
        assert!(!candidates(cx).is_empty());
        cx.simulate_keystrokes("escape");
        assert!(candidates(cx).is_empty(), "Esc で閉じる");
        assert!(
            panel.read_with(cx, |panel, _cx| panel.threads[panel.active].running),
            "候補を閉じる Esc でターンを止めない"
        );
        cx.simulate_keystrokes("s");
        assert!(
            candidates(cx).is_empty(),
            "閉じた `@` の続きでは開き直さない"
        );
        assert_eq!(composer_text(cx), "@docs");

        // メールアドレスでは開かない。
        set_text(cx, "mail foo@fle");
        assert!(candidates(cx).is_empty());
        let _ = std::fs::remove_file(settings_path);
    }

    /// 添付（＋context のチップ）は × で外すまで**毎回**先頭に `@パス` で付く。空白を含むパスは
    /// `@"…"` で囲む — 囲まないと Claude Code は空白の手前で切り、中身が添付されない（2026-09-30 に
    /// 同梱の claude を API へ繋がずに走らせて実測）。
    #[gpui::test]
    fn attachments_ride_every_turn_and_spaced_paths_are_quoted(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "attachment-prefix");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            let (command_tx, mut command_rx) = mpsc::unbounded::<SessionCommand>();
            panel.threads[active].command_tx = Some(command_tx);
            panel.dest_cwd = Some(std::env::temp_dir());
            panel.threads[active].context = vec![
                "docs/FLEET-V2.md".into(),
                "docs/病院AI機能 場面整理 (3).pdf".into(),
            ];
            let mut sent = |panel: &mut AgentPanel, prompt: &str, cx: &mut Context<AgentPanel>| {
                panel.send_prompt_text(prompt.to_string(), cx);
                panel.threads[active].running = false;
                match command_rx.try_recv() {
                    Ok(SessionCommand::Prompt(text)) => text,
                    other => panic!("prompt が送られていない: {other:?}"),
                }
            };
            let expected = |prompt: &str| {
                format!("@docs/FLEET-V2.md\n@\"docs/病院AI機能 場面整理 (3).pdf\"\n\n{prompt}")
            };
            assert_eq!(sent(panel, "見て", cx), expected("見て"));
            assert_eq!(sent(panel, "続き", cx), expected("続き"), "2 通目にも付く");
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// slash コマンドは本文 1 ブロックだけで送る: `@path` の添付も画像も付けない（Claude は末尾、
    /// Codex は先頭のブロックをコマンドとして読む）。添付は外さずに残り、次の通常の送信に付く。
    #[gpui::test]
    fn a_slash_command_is_sent_alone_and_keeps_the_attachments(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "slash-send");
        let root = std::env::temp_dir().join(format!(
            "necoder_slash_send_{}_{}",
            std::process::id(),
            now_unix_ms()
        ));
        std::fs::create_dir_all(&root).expect("一時ディレクトリを作れる");
        std::fs::write(root.join("shot.png"), [0x89, b'P', b'N', b'G']).expect("画像を置ける");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            let (command_tx, mut command_rx) = mpsc::unbounded::<SessionCommand>();
            panel.threads[active].command_tx = Some(command_tx);
            panel.dest_cwd = Some(root.clone());
            panel.set_prompt_context(active, "ROLE\n".to_string());
            panel.threads[active].context = vec!["src/lib.rs".into(), "shot.png".into()];

            panel.send_prompt_text("/compact".to_string(), cx);
            panel.threads[active].running = false;
            match command_rx.try_recv() {
                Ok(SessionCommand::Prompt(text)) => assert_eq!(text, "/compact"),
                other => panic!("slash は本文だけの Prompt で送る: {other:?}"),
            }
            assert_eq!(
                panel.threads[active].context,
                vec![
                    SharedString::from("src/lib.rs"),
                    SharedString::from("shot.png")
                ],
                "添付は外さない（画像も次の通常の送信まで残す）"
            );

            // パスで始まる依頼は slash ではない＝添付・画像・context を付けて送る。
            panel.send_prompt_text("/Users/me/a.rs を見て".to_string(), cx);
            panel.threads[active].running = false;
            match command_rx.try_recv() {
                Ok(SessionCommand::PromptWithImages { text, images }) => {
                    assert_eq!(
                        text,
                        "@src/lib.rs\n<necoder-context>\nROLE\n</necoder-context>\n\n/Users/me/a.rs を見て"
                    );
                    assert_eq!(images.len(), 1);
                }
                other => panic!("普通の依頼は添付つき: {other:?}"),
            }
            assert_eq!(
                panel.threads[active].context,
                vec![SharedString::from("src/lib.rs")],
                "画像は送った 1 通で外れる"
            );
        });
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_file(settings_path);
    }

    /// 目標（`/goal`）は届いた物をそのまま出し、null で消える。新しい会話では消え、引き継いだ
    /// 会話ではエージェントが送り直すまで残す。
    #[gpui::test]
    fn the_goal_follows_the_agent_and_resets_with_a_fresh_session(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "agent-goal");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            assert!(panel.render_goal(cx).is_none());
            let goal = acp_client::AgentGoal {
                objective: "テストを緑にする".into(),
                status: acp_client::GoalStatus::Paused,
            };
            panel.on_event(active, AgentEvent::GoalChanged(Some(goal.clone())), cx);
            assert_eq!(panel.threads[active].goal.as_ref(), Some(&goal));
            assert!(panel.render_goal(cx).is_some(), "composer の上に出る");

            // 目標への操作（O17）: 広告された物のうち、状態に合う物だけを出し、押すとエージェントへ送る。
            use acp_client::GoalAction::{Clear, Pause, Resume};
            assert_eq!(
                goal_actions_for(acp_client::GoalStatus::Paused, &[]),
                Vec::new(),
                "広告が無ければ出さない"
            );
            panel.on_event(
                active,
                AgentEvent::GoalControls(vec![Pause, Resume, Clear]),
                cx,
            );
            // 新しいセッションは操作を決め直す（広告が来なければ操作なし）。
            panel.on_event(
                active,
                AgentEvent::SessionStarted {
                    session_id: "other".into(),
                    resumed: true,
                    resumable: true,
                    steerable: false,
                },
                cx,
            );
            assert!(panel.threads[active].goal_actions.is_empty());
            panel.on_event(
                active,
                AgentEvent::GoalControls(vec![Pause, Resume, Clear]),
                cx,
            );
            assert_eq!(
                goal_actions_for(goal.status, &panel.threads[active].goal_actions),
                vec![Resume, Clear],
                "一時停止中は再開と取り消し"
            );
            assert_eq!(
                goal_actions_for(acp_client::GoalStatus::Active, &[Pause, Clear]),
                vec![Pause, Clear]
            );
            assert_eq!(
                goal_actions_for(acp_client::GoalStatus::Complete, &[Pause, Resume]),
                Vec::new()
            );
            let (command_tx, mut command_rx) = mpsc::unbounded::<SessionCommand>();
            panel.threads[active].command_tx = Some(command_tx);
            panel.send_goal_action(Resume, cx);
            assert!(
                matches!(command_rx.try_recv(), Ok(SessionCommand::Goal(Resume))),
                "押した操作がエージェントへ流れる"
            );
            panel.threads[active].command_tx = None;

            let started = |resumed: bool| AgentEvent::SessionStarted {
                session_id: "sess".into(),
                resumed,
                resumable: true,
                steerable: false,
            };
            panel.on_event(active, started(true), cx);
            assert!(
                panel.threads[active].goal.is_some(),
                "引き継いだ会話では残す"
            );
            panel.on_event(active, started(false), cx);
            assert!(panel.threads[active].goal.is_none(), "新しい会話では消す");

            panel.on_event(active, AgentEvent::GoalChanged(Some(goal)), cx);
            panel.on_event(active, AgentEvent::GoalChanged(None), cx);
            assert!(panel.threads[active].goal.is_none(), "null で消える");
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// 回帰テスト（O2 で待機中も更新を読むようにした副作用の手当て）: ターン終了で保存した本文に、
    /// 待機中に届いた増分を連結しない。連結すると増分は DB に二度と書かれない。新しいエントリに
    /// して、次の保存で残す。ターン中の増分はこれまでどおり 1 つのエントリへ連結する。
    #[gpui::test]
    fn chunks_after_a_saved_turn_start_a_new_entry(cx: &mut gpui::TestAppContext) {
        let settings_path = init_test_settings(cx, "idle-chunks");
        let db_path = std::env::temp_dir().join(format!(
            "necoder_agent_idle_chunks_{}_{}.db",
            std::process::id(),
            now_unix_ms()
        ));
        let storage = storage::Storage::open(&db_path).expect("DB を開ける");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let thread_id = panel.update(cx, |panel, cx| {
            panel.set_storage(storage.clone(), cx);
            let active = panel.active;
            panel.on_event(active, AgentEvent::TurnStarted, cx);
            panel.on_event(active, AgentEvent::AgentChunk("最初の答え".into()), cx);
            panel.on_event(active, AgentEvent::AgentChunk("の続き".into()), cx);
            panel.on_event(
                active,
                AgentEvent::TurnEnded {
                    reason: TurnEnd::Completed,
                },
                cx,
            );
            // 待機中に届いた本文（エージェントが自分で続けた・背景タスクの報告）。
            panel.on_event(active, AgentEvent::AgentChunk("待機中の報告".into()), cx);
            let texts: Vec<String> = panel.threads[active]
                .entries
                .iter()
                .filter_map(|entry| match entry {
                    Entry::Agent(text) => Some(text.to_string()),
                    _ => None,
                })
                .collect();
            assert_eq!(texts, vec!["最初の答えの続き", "待機中の報告"]);
            panel.persist_thread(active);
            panel.threads[active].id.clone()
        });
        let saved: Vec<String> = storage
            .load_recent_turns(&thread_id, 10)
            .expect("turns を読める")
            .into_iter()
            .map(|(_, content)| content)
            .collect();
        assert_eq!(saved, vec!["最初の答えの続き", "待機中の報告"]);
        let _ = std::fs::remove_file(settings_path);
        let _ = std::fs::remove_file(db_path);
    }

    /// 返事の後にエージェントが自分から動いて書いた本文は、その走りが終わった時に保存する（ターンの
    /// 終わりは来ない）。保存しないと、次に送る前に necoder を終えた時に会話から消える。書いている途中や
    /// ターンの途中では保存しない（途切れた本文を DB に残さない）。
    #[gpui::test]
    fn text_written_outside_a_turn_is_saved_when_the_agent_goes_quiet(
        cx: &mut gpui::TestAppContext,
    ) {
        use acp_client::background::BackgroundWork;
        let settings_path = init_test_settings(cx, "own-work-saved");
        // フォルダごと消す（DB が横に作る `-wal` なども残さない）。
        let folder = std::env::temp_dir().join(format!(
            "necoder_agent_own_work_saved_{}_{}",
            std::process::id(),
            now_unix_ms()
        ));
        let storage = storage::Storage::open(&folder.join("necoder.db")).expect("DB を開ける");
        let saved = |thread_id: &str| -> Vec<String> {
            storage
                .load_recent_turns(thread_id, 10)
                .expect("turns を読める")
                .into_iter()
                .map(|(_, content)| content)
                .collect()
        };
        let work = |running: bool, tasks: usize| {
            AgentEvent::BackgroundWork(BackgroundWork {
                running,
                tasks,
                wakeups: Vec::new(),
            })
        };
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            panel.set_storage(storage.clone(), cx);
            let active = panel.active;
            let thread_id = panel.threads[active].id.clone();
            let end_turn = |panel: &mut AgentPanel, cx: &mut Context<AgentPanel>| {
                panel.on_event(
                    active,
                    AgentEvent::TurnEnded {
                        reason: TurnEnd::Completed,
                    },
                    cx,
                );
            };
            panel.on_event(active, AgentEvent::TurnStarted, cx);
            panel.on_event(active, AgentEvent::AgentChunk("CI を待ちます。".into()), cx);
            end_turn(panel, cx);
            assert_eq!(saved(&thread_id), vec!["CI を待ちます。"]);

            // 裏のコマンドが終わり、自分から動き直す。
            panel.on_event(active, work(true, 0), cx);
            panel.on_event(active, AgentEvent::AgentChunk("CI が通".into()), cx);
            panel.on_event(active, work(true, 1), cx);
            assert_eq!(
                saved(&thread_id),
                vec!["CI を待ちます。"],
                "書いている途中の本文は保存しない"
            );
            panel.on_event(active, AgentEvent::AgentChunk("りました。".into()), cx);
            panel.on_event(active, work(false, 1), cx);
            assert_eq!(
                saved(&thread_id),
                vec!["CI を待ちます。", "CI が通りました。"],
                "走りが終わったら、出そろった本文を保存する"
            );

            // もう一度動き直した分は、前の本文に足さずに次の行として残る。
            panel.on_event(active, work(true, 0), cx);
            panel.on_event(active, AgentEvent::AgentChunk("公開しました。".into()), cx);
            panel.on_event(active, work(false, 0), cx);
            assert_eq!(saved(&thread_id).len(), 3);

            // ターンの本文は、これまでどおりターンの終わりに 1 度だけ書く（走っている印は先に落ちる）。
            panel.on_event(active, AgentEvent::TurnStarted, cx);
            panel.on_event(active, work(true, 0), cx);
            panel.on_event(
                active,
                AgentEvent::AgentChunk("どういたしまして。".into()),
                cx,
            );
            panel.on_event(active, work(false, 0), cx);
            assert_eq!(saved(&thread_id).len(), 3);
            end_turn(panel, cx);
        });

        // 再起動 = 同じ DB を別のパネルが読み直す。
        let restarted = cx.new(|cx| AgentPanel::new(Theme::dark(), cx));
        restarted.update(cx, |panel, cx| {
            panel.set_storage(storage.clone(), cx);
            let texts: Vec<&str> = panel.threads[panel.active]
                .entries
                .iter()
                .filter_map(|entry| match entry {
                    Entry::Agent(text) => Some(text.as_ref()),
                    _ => None,
                })
                .collect();
            assert_eq!(
                texts,
                vec![
                    "CI を待ちます。",
                    "CI が通りました。",
                    "公開しました。",
                    "どういたしまして。",
                ]
            );
        });
        std::fs::remove_file(settings_path).ok();
        std::fs::remove_dir_all(folder).ok();
    }

    /// O11: ターンのトークンとコスト（会話の累計の差分）を台帳へ書き、レート制限はエージェントごとの
    /// 置き場（Global）へ重ねる。再起動後に引き継いだ会話のコストは、台帳の最後の累計を基準にする
    /// （過去の分を 1 ターンに載せない）。
    #[gpui::test]
    fn turn_usage_is_recorded_and_rate_limits_are_shared(cx: &mut gpui::TestAppContext) {
        use acp_client::usage::{LimitStatus, LimitWindow, RateLimits, TurnTokens, WindowUsage};
        let settings_path = std::env::temp_dir().join(format!(
            "necoder_agent_usage_{}_{}.json",
            std::process::id(),
            now_unix_ms()
        ));
        std::fs::write(
            &settings_path,
            r#"{"onboarded":true,"agent_auto_name":false,"tier2_summaries":false,"sound_done":"off"}"#,
        )
        .expect("設定を書ける");
        cx.update(|cx| settings::init(Some(settings_path.clone()), None, cx));
        let db_path = std::env::temp_dir().join(format!(
            "necoder_agent_usage_{}_{}.db",
            std::process::id(),
            now_unix_ms()
        ));
        let storage = storage::Storage::open(&db_path).expect("DB を開ける");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let now_secs = now_unix_ms() / 1000;
        let turn =
            |panel: &mut AgentPanel, cost: f64, tokens: u64, cx: &mut Context<AgentPanel>| {
                let active = panel.active;
                panel.on_event(active, AgentEvent::TurnStarted, cx);
                panel.on_event(
                    active,
                    AgentEvent::SessionCost {
                        amount: cost,
                        currency: "USD".into(),
                    },
                    cx,
                );
                panel.on_event(
                    active,
                    AgentEvent::TurnUsage(TurnTokens {
                        input: tokens / 2,
                        output: tokens / 2,
                        total: tokens,
                        ..TurnTokens::default()
                    }),
                    cx,
                );
                panel.on_event(
                    active,
                    AgentEvent::TurnEnded {
                        reason: TurnEnd::Completed,
                    },
                    cx,
                );
            };
        let thread_id = panel.update(cx, |panel, cx| {
            panel.set_storage(storage.clone(), cx);
            let active = panel.active;
            panel.on_event(
                active,
                AgentEvent::SessionStarted {
                    session_id: "session-1".into(),
                    resumed: false,
                    resumable: true,
                    steerable: false,
                },
                cx,
            );
            panel.on_event(
                active,
                AgentEvent::RateLimits(RateLimits {
                    status: Some(LimitStatus::Warning),
                    windows: vec![WindowUsage {
                        window: LimitWindow::FiveHour,
                        used_percent: Some(85.0),
                        resets_at: Some(now_secs + 3_600),
                    }],
                }),
                cx,
            );
            turn(panel, 0.4, 100, cx);
            turn(panel, 1.0, 50, cx);
            let limits = cx
                .try_global::<usage::UsageLimits>()
                .expect("レート制限の置き場がある");
            let claude = limits.agent("Claude Code").expect("スレッドの agent の値");
            assert!(claude.near_limit(now_secs), "85% は目立たせる");
            assert_eq!(panel.active_agent().as_deref(), Some("Claude Code"));
            panel.threads[active].id.clone()
        });
        // 台帳への追記は背景で行う（R11・UI スレッドで DB を待たない）。
        cx.run_until_parked();
        let rows = storage.daily_usage(0, 0).expect("集計を読める");
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].agent, "Claude Code");
        assert_eq!(rows[0].turns, 2);
        assert_eq!(rows[0].total_tokens, Some(150));
        assert!(
            (rows[0].cost_usd.expect("コスト") - 1.0).abs() < 1e-9,
            "{rows:?}"
        );

        // 再起動の真似: スレッドの記憶を消し、同じ会話を引き継ぐ。最初の累計（1.3）は過去の 1.0 を含む。
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            panel.threads[active].usage = usage::CostMeter::default();
            panel.on_event(
                active,
                AgentEvent::SessionStarted {
                    session_id: "session-1".into(),
                    resumed: true,
                    resumable: true,
                    steerable: false,
                },
                cx,
            );
            turn(panel, 1.3, 10, cx);
        });
        cx.run_until_parked();
        let rows = storage.daily_usage(0, 0).expect("集計を読める");
        assert!(
            (rows[0].cost_usd.expect("コスト") - 1.3).abs() < 1e-9,
            "引き継いだ会話は差分の 0.3 だけ足す: {rows:?}"
        );
        assert_eq!(
            storage.last_session_cost(&thread_id).expect("読める"),
            Some(1.3)
        );

        // コストだけ知らせてトークンを知らせないターン（R08）: トークンは 0 ではなく「無い」まま書き、
        // 合計には足さない（報告のあったターンの数で分かる）。
        panel.update(cx, |panel, cx| {
            let active = panel.active;
            panel.on_event(active, AgentEvent::TurnStarted, cx);
            panel.on_event(
                active,
                AgentEvent::SessionCost {
                    amount: 1.5,
                    currency: "USD".into(),
                },
                cx,
            );
            panel.on_event(
                active,
                AgentEvent::TurnEnded {
                    reason: TurnEnd::Completed,
                },
                cx,
            );
        });
        cx.run_until_parked();
        let rows = storage.daily_usage(0, 0).expect("集計を読める");
        assert_eq!(rows[0].turns, 4, "{rows:?}");
        assert_eq!(
            rows[0].total_tokens,
            Some(160),
            "報告の無いターンは足さない"
        );
        assert_eq!(rows[0].token_turns, 3, "トークンを報告したのは 3 ターン");
        assert_eq!(rows[0].cost_turns, 4, "{rows:?}");
        assert!(
            (rows[0].cost_usd.expect("コスト") - 1.5).abs() < 1e-9,
            "{rows:?}"
        );
        let _ = std::fs::remove_file(settings_path);
        let _ = std::fs::remove_file(db_path);
    }

    /// R08: 同じ Claude Code でも、認証の環境（設定 `agent_servers.claude.env`）を変えた前後で立てた
    /// 2 本のセッションの知らせは別々の鍵へ重なり、混ざらない。動いているセッションは後で設定を変えても
    /// 立てた時の鍵のまま。statusbar のチップ（`active_usage_key`）はいまのスレッドの鍵に従う。
    /// プロセスは起こさない（鍵は本番の `start_session` と同じく、立てる時の宛先と設定から作る）。
    #[gpui::test]
    fn rate_limits_of_two_auth_environments_do_not_mix(cx: &mut gpui::TestAppContext) {
        use acp_client::usage::{LimitStatus, LimitWindow, RateLimits, WindowUsage};
        let settings_path = std::env::temp_dir().join(format!(
            "necoder_agent_usage_keys_{}_{}.json",
            std::process::id(),
            now_unix_ms()
        ));
        std::fs::write(
            &settings_path,
            r#"{"onboarded":true,"agent_auto_name":false,"tier2_summaries":false,"sound_done":"off","agent_prewarm":false,
                "agent_servers":{"claude":{"type":"registry","env":{"CLAUDE_CODE_OAUTH_TOKEN":"token-work"}}}}"#,
        )
        .expect("設定を書ける");
        cx.update(|cx| settings::init(Some(settings_path.clone()), None, cx));
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let now_secs = now_unix_ms() / 1000;
        let limits_at = |percent: f64| {
            AgentEvent::RateLimits(RateLimits {
                status: Some(LimitStatus::Allowed),
                windows: vec![WindowUsage {
                    window: LimitWindow::FiveHour,
                    used_percent: Some(percent),
                    resets_at: Some(now_secs + 3_600),
                }],
            })
        };
        // セッションを立てたのと同じにする: 送信路と、立てる時の宛先と設定で決まる鍵をスレッドに持たせる。
        let attach = |panel: &mut AgentPanel,
                      index: usize,
                      cx: &mut Context<AgentPanel>|
         -> (usage::UsageKey, mpsc::UnboundedReceiver<SessionCommand>) {
            let key = panel.prospective_usage_key(index, cx);
            let (command_tx, commands) = mpsc::unbounded::<SessionCommand>();
            panel.threads[index].command_tx = Some(command_tx);
            panel.threads[index].usage_key = Some(key.clone());
            (key, commands)
        };

        // 1 本目: 仕事用のトークンでセッションを立てる。
        let (first, work, _first_commands) = panel.update(cx, |panel, cx| {
            let first = panel.active;
            let (work, commands) = attach(panel, first, cx);
            (first, work, commands)
        });
        // 設定の env を個人用のトークンへ変えてから、2 本目のセッションを立てる。
        cx.update(|_window, cx| {
            settings::set_user_value(
                cx,
                "agent_servers",
                serde_json::json!({
                    "claude": {"type": "registry", "env": {"CLAUDE_CODE_OAUTH_TOKEN": "token-personal"}}
                }),
            )
            .expect("設定を書き換えられる");
        });
        let (second, personal, _second_commands) = panel.update(cx, |panel, cx| {
            let second = panel.new_thread_index(cx);
            let (personal, commands) = attach(panel, second, cx);
            (second, personal, commands)
        });
        assert_ne!(work, personal, "認証の環境が違えば別の鍵");
        assert_eq!(
            work.profile.as_ref(),
            "",
            "置き場のパスではなく env の指紋で分かれる"
        );

        panel.update(cx, |panel, cx| {
            // 設定は個人用に変わった後でも、1 本目のセッションの知らせは仕事用の鍵へ。
            panel.on_event(first, limits_at(20.0), cx);
            panel.on_event(second, limits_at(70.0), cx);
            let limits = cx
                .try_global::<usage::UsageLimits>()
                .expect("レート制限の置き場がある");
            assert_eq!(
                limits.get(&work).map(|limits| limits.headline(now_secs)),
                Some(vec![(LimitWindow::FiveHour, 20.0)])
            );
            assert_eq!(
                limits
                    .get(&personal)
                    .map(|limits| limits.headline(now_secs)),
                Some(vec![(LimitWindow::FiveHour, 70.0)])
            );
            assert!(
                limits.agent("Claude Code").is_none(),
                "既定の環境の鍵には何も重ねない"
            );
            assert_eq!(limits.agents().count(), 2);

            // チップはいまのスレッドの鍵を見る。
            assert_eq!(panel.active, second);
            assert_eq!(panel.active_usage_key(cx), Some(personal.clone()));
            panel.focus_thread(first, cx);
            assert_eq!(
                panel.active_usage_key(cx),
                Some(work.clone()),
                "前の設定で立てたセッションのスレッドは、前の鍵の値を出す"
            );
            // セッションが畳まれたスレッドは、今の設定で立て直した時の鍵を見る（前の鍵の値を今の値として
            // 見せない）。
            panel.threads[first].command_tx = None;
            assert_eq!(panel.active_usage_key(cx), Some(personal.clone()));
            // 畳んだ後に遅れて届いた前のセッションの知らせも、そのセッションの鍵へ。
            panel.on_event(first, limits_at(25.0), cx);
            let limits = cx
                .try_global::<usage::UsageLimits>()
                .expect("レート制限の置き場がある");
            assert_eq!(
                limits.get(&work).map(|limits| limits.headline(now_secs)),
                Some(vec![(LimitWindow::FiveHour, 25.0)])
            );
            assert_eq!(
                limits
                    .get(&personal)
                    .map(|limits| limits.headline(now_secs)),
                Some(vec![(LimitWindow::FiveHour, 70.0)])
            );
        });
        let _ = std::fs::remove_file(settings_path);
    }
}
