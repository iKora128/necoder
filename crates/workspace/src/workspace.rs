//! workspace — レール（プロジェクト切替）+ 左ドックのエクスプローラ + 中央エディタ + ステータスバー。
//!
//! ARCHITECTURE §5: 1 窓 = アクティブな (project, branch)。レール = 窓内切替。UI-SPEC §1.3 の色の
//! 許可リストに従い、**プロジェクト色**はレール枠/リング・ツリー選択の左バー・キャレットにのみ流す。
//! 状態（開プロジェクト・アクティブ・開ファイル）は necoder.db の `window_sessions` に 1 窓 1 行で保存し、
//! 再起動で全窓を復元する（`persistence.rs`）。

pub(crate) use crate::persistence::{
    encode_window_session, PersistedProject, PersistedState, RestoredTabs, WindowPersistence,
    WindowSessionWriter,
};
pub(crate) use crate::updater;
pub(crate) use agent_panel::AgentPanel;
pub(crate) use editor_core::{Buffer, Selection};
pub(crate) use editor_view::{
    ComposerEvent, EditorHoverEvent, EditorInputEvent, EditorView, PositionSnapshot,
};
pub(crate) use explorer::{
    ContextMenu as ExplorerContextMenu, Explorer, ExplorerProject, Naming as ExplorerNaming,
    NamingKind, TreeRow, ViewMode as ExplorerView,
};
pub(crate) use futures::StreamExt as _; // LSP 通知 pump の `.next()`
pub(crate) use git_ui::{BranchMenu as BranchMenuState, GitPanel, RepositorySnapshot};
pub(crate) use gpui::{
    actions, div, point, prelude::*, px, size, svg, Animation, AnimationExt, App, Bounds,
    ClickEvent, ClipboardItem, Context, CursorStyle, Div, Entity, EventEmitter, ExternalPaths,
    FocusHandle, Focusable, FontWeight, Hsla, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Point, SharedString, Stateful, StyleRefinement,
    Subscription, TitlebarOptions, Window, WindowBounds, WindowControlArea, WindowOptions,
};
pub(crate) use host::Host;
pub(crate) use lang::lsp::{
    apply_text_edits_to_string, language_server_for, parse_definition, parse_hover_lines,
    parse_text_edits, parse_workspace_edit,
};
pub(crate) use project::{GraphCommit, ProjectSource, StatusKind, Worktree};
pub(crate) use review_view::{ReviewContext, ReviewEvent, ReviewView};
pub(crate) use search_ui::{SearchPanel, SearchPanelEvent};
pub(crate) use std::collections::HashMap;
pub(crate) use std::ops::{Deref, DerefMut, Range};
pub(crate) use std::path::{Path, PathBuf};
pub(crate) use std::rc::Rc;
pub(crate) use std::sync::Arc;
pub(crate) use terminal_view::{TerminalDock, TerminalDockEvent, TerminalLaunch, TerminalView};
pub(crate) use theme_core::{project_color, Theme, ThemeSource};
pub(crate) use ui::Tooltip;
pub(crate) use ui::{DraggedFile, Picker, PickerEvent, PickerItem};

// ── 子モジュール（Rust の descendant 可視性で hub の private にアクセス可能）──
mod chrome;
use chrome::terminal_on_right;
mod client_decorations;
mod commands;
mod control_ipc;
mod control_view;
mod dev_probes;
mod dock_badge;
mod explorer_controller;
mod explorer_view;
mod fleet_stage;
mod fleet_view;
mod image_view;
mod new_task_dialog;
mod pdf_view;
mod remote_control;
mod web_preview_view;
mod web_tabs;
pub(crate) use image_view::ImageView;
pub(crate) use pdf_view::PdfView;
pub(crate) use web_preview_view::{
    static_tab_file, static_tab_key, web_tab_key, web_tab_url, PickTarget, WebPreviewEvent,
    WebPreviewView,
};
mod about;
mod attention;
mod cleanup;
mod conflicts;
mod editor_manners;
mod font_settings;
mod git_controller;
mod git_view;
mod herd_view;
mod history_view;
mod inbox;
mod keep_awake;
mod keymap_editing;
mod notifications;
mod overlays;
mod ports;
mod power_source;
mod quit_guard;
mod rail;
mod rail_view;
mod remote_connection;
mod remote_ssh;
mod remote_transfer;
mod resources;
mod shortcut_sheet;
mod ssh_register;
mod statusbar_items;
mod system_notifications;
mod terminal_colors;
mod terminal_float;
mod terminal_rename;
mod terminal_settings;
mod terminal_tabs;
mod usage_view;
mod worktree_delete;
pub use client_decorations::{
    identify_window, window_app_id, APP_ID, WINDOW_BACKGROUND, WINDOW_DECORATIONS,
};
pub use control_ipc::control_socket_path;
pub use font_settings::install_font_settings;
pub use keep_awake::install_keep_awake;
pub(crate) use quit_guard::intercept_window_close;
pub use quit_guard::{quit_now, request_quit, AppStorage};
pub use system_notifications::install_agent_notifications;
pub use terminal_settings::install_terminal_settings;
// 制御 IPC の足回り（unix socket / 名前付きパイプ）。CLI 側（necoder の fleet.rs）も使う。
// 実体は GPUI を知らない `control_transport` crate（スマホ連携のホスト `remote_control` も同じ物を使う）。
pub use control_transport::{ControlListener, ControlStream};
mod captain;
mod captain_proposals;
pub use captain_proposals::{
    new_proposal_id, validate_proposed_tasks, ProposedTask, CAPTAIN_MCP_TOOLS,
    CAPTAIN_ONLY_MCP_TOOLS, MAX_PROPOSED_TASKS,
};
mod captain_recommendations;
pub use captain_recommendations::{
    validate_recommendation, RecommendationRequest, RecommendationVerdict,
    MAX_RECOMMENDATION_REASON_CHARS,
};
mod chat_view;
pub(crate) use captain::is_captain_thread_name;
mod fleet_sidebar;
mod task_creation;
mod task_details;
mod todo_panel;
pub(crate) use todo_panel::*;
mod editor_area;
pub(crate) use editor_area::*;
mod panels;
mod project_colors;
mod project_session;
mod project_switch;
mod project_watcher;
mod review_controller;
pub(crate) use commands::*;
pub(crate) use panels::*;
pub(crate) use project_colors::*;
pub(crate) use project_session::*;

actions!(
    workspace,
    [
        FileFinder,
        ProjectSwitcher,
        ProjectSearch,
        // ⌘F バッファ内検索 / ⌥⌘F 置換つき（M10）。
        BufferSearch,
        BufferReplace,
        ThemeSelector,
        // ⌘K⌘C プロジェクト色ピッカー（Peacock 拡張）。
        ProjectColor,
        ToggleTerminal,
        // ターミナルの置き場所を下 ↔ 右で切り替える（settings.json の `terminal_position`）。
        ToggleTerminalPosition,
        // 端末をエディタ領域のタブで開く / 下ドックの前にいる端末をエディタ領域へ移す（O24）。
        NewTerminalTab,
        MoveTerminalToEditor,
        // どこからでも呼べる端末（プロジェクトに紐付かない・浮かべる・⌃`・O24 / C13）。
        ToggleFloatingTerminal,
        // 衝突の解決（キャレットの衝突を今の側 / 入ってくる側 / 両方で・次へ・中止・O19 / E05）。
        ResolveConflictOurs,
        ResolveConflictTheirs,
        ResolveConflictBoth,
        NextConflict,
        AbortMergeOrRebase,
        // キャレットの衝突の今の側 / 元 / 入ってくる側を横に並べて見る（O19 / E05）。
        ShowConflictSideBySide,
        GoToDefinition,
        TriggerCompletion,
        // hover をキーで出す（マウス dwell と同じポップアップ。⌘K ⌘I = VSCode 互換）。
        ShowHover,
        // ナビゲーション履歴（⌃- 戻る / ⌃⇧- 進む・M10-11）。
        NavigateBack,
        NavigateForward,
        // ⌃G 行ジャンプ（M10-12）。
        GoToLine,
        // フォーマット（⌥⇧F・M11）と保存（⌘S = 保存時フォーマットのフック地点）。
        Format,
        SaveActive,
        // rename（F2・M11）。
        Rename,
        // ⌘I インライン編集（選択+指示 → その場 diff → accept/reject・M12-8）。
        InlineEdit,
        // Todo ボード（.necoder/todos.md・M12-10）。
        ToggleTodoBoard,
        // 編隊 herd サイドバー（状態一覧・M14）。
        // 編隊モード（全画面 = herd + 系譜グラフ + グリッド + ニュース・M14）。
        ToggleFleet,
        /// Captain の会話へ寄せる（⌘0・FLEET-V2 §7）。未任命なら設定ホームへ。
        FocusCaptain,
        // solo で AI パネルだけを全画面に（2026-07-27）。エディタもエクスプローラも畳んで
        // チャット 1 枚にする＝「ファイルを開かずに全部 AI に任せる」使い方のための面。
        ToggleAgentFullScreen,
        // 管制タブ（編隊中央のダッシュボード・FLEET-CONTROL-PLAN P3）。編隊モードごと開く。
        // 管制: 要対応キューの先頭へ没入（⏎・P3）。
        ControlNext,
        NewTask,
        StageOne,
        StageTwo,
        StageThree,
        ToggleLineage,
        // ⌘⇧P コマンドパレット（M13）。
        CommandPalette,
        // ⌘K⌘S キーボードショートカット一覧（既定 keymap から自動生成・参照専用オーバーレイ）。
        ShortcutSheet,
        // バグ報告（GitHub new issue を環境情報つきで開く・M13 公開準備）。
        ReportBug,
        // ログのフォルダを OS のファイルマネージャで開く（メニュー「ヘルプ」・O27 / H29）。
        OpenLogs,
        // 使い方の文書（docs/MANUAL.md・GitHub）をブラウザで開く（メニュー「ヘルプ」・O27 / H29）。
        OpenManual,
        // 設定画面を開く（⌘, / メニュー「設定…」・M13 メニューバー）。
        OpenSettings,
        // user settings.json をエディタタブで開く（設定画面のボタン / パレット。真実のファイルへの直行便）。
        OpenSettingsJson,
        // 最近使った項目を開く…（ランチャー起動。Enter=レール / ⌘⏎=新窓・M13 メニューバー）。
        OpenRecent,
        // 開く…（ネイティブのフォルダ選択ダイアログ・M13 メニューバー）。
        OpenDialog,
        // About モーダル（メニュー「necoder について」。アイコン + バージョン + 更新確認）。
        About,
        // 使用量の統計（日付 × エージェントのトークンとコスト・直近 30 日・O11）。
        UsageStats,
        // 使用量のポップオーバー（statusbar のチップと同じ。チップは値が無いと出ないので、
        // ACP で知らせてこない Codex の入口を兼ねる・O11）。
        ShowUsageLimits,
        // メニュー「アップデートを確認…」。About モーダルを開いて即確認する。
        CheckForUpdates,
        // 開いているファイルの `path:行`（範囲なら `path:10-14`）をコピー（⌘⌥C・O26）。
        CopyPathWithLine,
        // 選んだ行を `path:行` と抜粋にして Agent パネルの入力欄へ足す（⌥⌘K・送信はしない・O29 / D04）。
        QuoteSelectionInThread,
        // タブを全部閉じる（⌘K ⌘W・未保存のタブは残す・O26）。
        CloseAllTabs,
        // アクティブなタブのピン留めを付ける / 外す（⌘K ⇧⏎・O26）。
        TogglePinTab,
        // 開いているファイルを外部のエディタ / ターミナルで開く（パレット・O26）。
        OpenInVsCode,
        OpenInCursor,
        OpenInZed,
        OpenInTerminal,
        // necoder の中で動いている開発サーバのポート（開く / 止める・O5）。
        ShowPorts,
        // 通知の履歴（titlebar のベルと同じ一覧・O13）。
        ShowInbox,
        // リソース（necoder と子プロセスのメモリをプロジェクトごとに・O22）。
        ShowResources,
        // 片付け（いまのリポジトリの Task をまとめて終了 / worktree を削除・O22）。
        ShowCleanup,
        // Fleet サイドバーの ⌘⌫ / Delete: 選んだ Task（無ければ前面の Task）に印を付けて片付けを開く（O21・A26）。
        CleanupTask,
        // macOS 標準のアプリ/ウィンドウ操作（メニューバー用・M13。handlers は workspace root）。
        Hide,
        HideOthers,
        ShowAll,
        Minimize,
        Zoom,
        // リモート SSH ホストピッカー（~/.ssh/config・M13）。
        RemoteSsh,
        // SSH の接続を確かめる（O37・ホストを選んで `ssh host true` を 1 回）。
        TestSshConnection,
        // 接続先を ~/.ssh/config に登録する（O37・G01）。
        RegisterSshHost,
        // スレッド履歴（過去スレッド一覧 → 復元・#5 / エージェントの過去の会話・全文検索・O15）。
        ThreadHistory,
        // いま見ているスレッドを新しいセッションで続ける（O15・パレット）。
        ContinueInNewSession,
        // code actions（⌘.・M11）と参照検索（⇧F12・M11）。
        CodeActions,
        FindReferences,
        // diff タブ（HEAD vs バッファ・M11-9）と hunk 移動（F7・M11-9）。
        OpenDiff,
        // 変更レビュー（worktree の全変更を 1 画面で・パレット「Git: 変更をレビュー」）。
        OpenReview,
        NextHunk,
        PrevHunk,
        // シンボル（⌘⇧O アウトライン / ⌘T ワークスペース・M11）と診断移動（F8・M11）。
        OutlineSymbols,
        WorkspaceSymbols,
        NextDiagnostic,
        PrevDiagnostic,
        DiagnosticsPanel,
        SplitRight,
        ToggleGitPanel,
        CloseTab,
        RestoreClosedTab,
        NewThread,
        // エージェントを決めて新規スレッド（B28）。並びは editor_area::tabs::AGENT_THREAD_LABELS と同じ。
        // 既定のキーは無い（keymap.json で好きなキーへ）。
        NewThreadClaudeCode,
        NewThreadCodex,
        NewThreadCopilot,
        NewThreadQwenCode,
        NewThreadOpenCode,
        NewThreadKimi,
        NewThreadGrok,
        // エディタタブの切替（⌘{ / ⌘} = ⌘⇧[ / ⌘⇧]）。M10 複数タブ。
        SelectNextTab,
        SelectPrevTab,
        // AI スレッドタブの切替（Chrome 風。⌘⌥←→ / ⌃Tab）。
        SelectNextThread,
        SelectPrevThread,
        // アクティブ (project, branch) を新しいウィンドウで開く（⌘⇧N。ウィンドウモデル §5）。
        // 当初 ROADMAP は ⌘⏎ を想定したが、composer の agent::SubmitPrompt と衝突するため
        // 慣例的な ⌘⇧N に変更（Editor コンテキストの ⌘⏎ は送信のまま温存）。
        NewWindow,
        // レール上のプロジェクト N 番へ切替（⌘1..9）。窓内切替＝ウィンドウモデル §5。
        ActivateProject1,
        ActivateProject2,
        ActivateProject3,
        ActivateProject4,
        ActivateProject5,
        ActivateProject6,
        ActivateProject7,
        ActivateProject8,
        ActivateProject9,
        NextProject,
        PrevProject,
        // Chat モード（`docs/CHAT.md`）。プロジェクトに紐づかない会話の面。
        ToggleChat,
        NewChat,
        // Web タブ（localhost の開発サーバ）を開く入力欄（パレット「プレビュー: localhost を開く…」）。
        OpenLocalhostPreview,
        // Web タブの Design Mode（⌘⇧D・要素を選んで composer へ添える）。
        ToggleDesignMode,
        // Web タブの Web Inspector を開く / 閉じる（ツールバーの `</>`・パレット。macOS は別の窓で開く）。
        ToggleWebInspector,
        // エクスプローラのファイル操作を 1 手戻す（⌘Z・Explorer コンテキストだけ・H30）。
        UndoFileOperation,
        // アクティブな HTML ファイルを内蔵の配信で Web タブに開く（Design Mode が使える）。
        OpenHtmlInWebTab,
    ]
);

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum PickerMode {
    Files,
    Projects,
    Themes,
    /// ⌘⇧O アウトライン（tree-sitter）。id は `picker_symbol_rows` の添字。
    Symbols,
    /// ⌘T ワークスペースシンボル（LSP）。id は `picker_workspace_symbols` の添字。
    WorkspaceSymbols,
    /// ⌘⇧P コマンドパレット（M13）。id は [`CommandRegistry`] の添字。
    Commands,
    /// リモート SSH ホストピッカー（M13）。id は `picker_ssh_hosts` の添字（末尾 id = 手入力）。
    SshHosts,
    /// 「＋」統一オープン: 開く系アクション + 最近（local/remote 混在）。id は `picker_open_rows` の添字。
    OpenLauncher,
    /// Web タブの URL 入力（ポート番号か localhost の URL だけ・`web_tabs.rs`）。行は入力の確定 1 行だけ。
    PreviewUrl,
    /// 書体を選ぶ（O27・設定の「選ぶ…」から）。id 0 = 既定に戻す、1.. = `picker_fonts` の添字 + 1。
    Fonts,
    /// 手元のターミナルのシェルを選ぶ（O25）。id 0 = 既定に戻す、1.. = `picker_shells` の添字 + 1。
    Shells,
    /// ターミナルの「▾」: シェルを選んで新しい端末を開く（設定は変えない）。id = `picker_shells` の添字。
    ShellsForNewTerminal,
}

/// ⌘P の作成アクション行の id（空プロジェクト用）。ファイル添字（最大 50k）と衝突しない番兵値。
pub(crate) const FINDER_ACTION_NEW_FILE: usize = usize::MAX - 1;
pub(crate) const FINDER_ACTION_NEW_DIR: usize = usize::MAX;
/// ⌘P の一致なしの行「無視されたファイルも探す」（2 回目・D19）と、2 回目でも無かった時の行。
pub(crate) const FINDER_ACTION_SEARCH_IGNORED: usize = usize::MAX - 2;
pub(crate) const FINDER_ACTION_IGNORED_EMPTY: usize = usize::MAX - 3;

const RAIL_WIDTH: f32 = 46.0;
const DOCK_WIDTH: f32 = 218.0;
const DOCK_MIN: f32 = 150.0;
const DOCK_MAX: f32 = 640.0;
const ROW_HEIGHT: f32 = 23.0;
const INDENT: f32 = 14.0;
const AGENT_DOCK_WIDTH: f32 = 440.0; // Agent パネル既定幅（ドラッグで可変）
const AGENT_DOCK_MIN: f32 = 320.0;
const AGENT_DOCK_MAX: f32 = 900.0; // 幅を測れない場面のフォールバック上限
/// Agent ドックをどれだけ広げても中央エディタに最低これだけは残す（ウィンドウ相対の上限計算に使う）。
const MIN_CENTER_WIDTH: f32 = 360.0;
const RESIZE_HANDLE_WIDTH: f32 = 6.0;
/// 下段ドック（編隊のニュース/ターミナル・solo のターミナル）の既定と可動域。
/// 既定 = ターミナルが最初から使える高さ（旧・固定 240px を踏襲）。ニュース 5〜6 行に寄せた 132px は
/// ターミナルには浅すぎた（実測 ~8 行・ヘッダ込みで実質 6 行）ため引き上げた。上縁ドラッグで可変。
const BOTTOM_DOCK_HEIGHT: f32 = 240.0;
const BOTTOM_DOCK_MIN: f32 = 60.0;
const BOTTOM_DOCK_MAX: f32 = 900.0;
/// 右に置いたターミナル（`terminal_position: "right"`）の既定幅と可動域。80 桁＋余白が入る幅を既定に。
const SIDE_TERMINAL_WIDTH: f32 = 560.0;
const SIDE_TERMINAL_MIN: f32 = 240.0;
const TITLEBAR_HEIGHT: f32 = 38.0;
/// 窓を開くときの `WindowOptions::is_movable`。**Windows だけ true**。
///
/// mac は自前 titlebar のドラッグを `start_window_move` で行うので false（true だと macOS が
/// titlebar を system 所有扱いし、クリック遅延やダブルクリック判定が狂う）。
///
/// Windows は固定 rev の gpui に `start_window_move` の実装が無く（既定の空実装）、
/// 窓を動かす経路は「`WindowControlArea::Drag` の上で `WM_NCHITTEST` に `HTCAPTION` を返す」
/// だけ。gpui はこれを `is_movable` が true のときしか返さないので、false のままだと
/// **窓をドラッグで動かす手段が無い**（2026-10-09 Windows 11 のユーザー報告。最大化と
/// Win+矢印は効くのに移動だけできない、という症状）。
pub const WINDOW_IS_MOVABLE: bool = cfg!(target_os = "windows");
const TABSTRIP_HEIGHT: f32 = 34.0;
const BREADCRUMB_HEIGHT: f32 = 26.0;
const STATUSBAR_HEIGHT: f32 = 26.0;
/// macOS のネイティブ信号機（appears_transparent 時も残る）を避けるための左余白。
const TRAFFIC_LIGHT_INSET: f32 = 92.0; // ネイティブ信号機とプロジェクトピルの間に余白を持たせる

/// titlebar / statusbar のドックトグルが指すドック。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Dock {
    Left,
    Right,
    Bottom,
}

/// タブの中身（ARCHITECTURE §3 の Pane/Item 多態化。具体型 5 つ: エディタ / 画像 / PDF / 変更レビュー / Web）。
/// enum で足す方式 — trait 化は「編集も保存もしない表示専用タブ」以外の Item が要ったときに再考する。
pub(crate) enum TabContent {
    Editor {
        editor: Entity<EditorView>,
        /// このタブのバッファ変更監視（再描画 + LSP didChange）。タブごとに持つ。
        _observation: Subscription,
        /// 確定入力の購読（補完の自動トリガ・M10）。
        _input_subscription: Subscription,
        /// hover dwell の購読（LSP hover・M10）。
        _hover_subscription: Subscription,
        /// 整形プレビュー（Markdown）のリンクの購読（URL は Web タブ / ブラウザ・ファイルはタブで開く）。
        _link_subscription: Subscription,
        /// フォーカスが外れた時の自動保存の購読（O26・設定 `auto_save`）。
        _blur_subscription: Subscription,
    },
    /// 画像タブ（FEATURES §2 の画像プレビュー）。編集・保存・LSP・hot exit の対象外。
    Image(Entity<ImageView>),
    /// PDF タブ。中身は OS のビューア（WKWebView / WebView2）を載せたネイティブ子ビュー。
    /// 画像タブと同じく編集・保存・LSP・hot exit の対象外。
    Pdf(Entity<PdfView>),
    /// 変更レビュー（session の `ReviewView` を載せる一時タブ・永続化しない）。
    Review(Entity<ReviewView>),
    /// Web タブ（localhost の開発サーバ・`web_preview_view`）。鍵は URL（[`web_tab_key`]）。
    /// 表示専用タブで、編集・保存・LSP・hot exit の対象外。
    Web {
        view: Entity<WebPreviewView>,
        /// タイトル・読み込みの変化でタブ名を描き直す。
        _observation: Subscription,
        /// Design Mode で選ばれた要素を composer へ添える。
        _events: Subscription,
    },
    /// 端末タブ（O24・`terminal_tabs`）。PTY は session の `terminal_dock` が `session` の id で持ち、
    /// タブは見せるだけ。鍵は [`terminal_tabs::terminal_tab_key`]。一時タブ（窓セッションに残さない）。
    Terminal {
        view: Entity<TerminalView>,
        session: u64,
        /// 名前（シェルのタイトル・人が付けた名前）の変化でタブ名を描き直す。出力のたびには描かない。
        _title: Subscription,
    },
}

/// ペインに載る 1 タブ（M10 複数タブ）。`path` はタブの同一判定と永続化のキー。
pub(crate) struct EditorTab {
    path: PathBuf,
    content: TabContent,
    /// 一時タブ（diff タブ等・M11-9）。永続化・⌘⇧T 復元・LSP から除外する。
    transient: bool,
    /// ピン留め（O26）。ピン留めしたタブは常にタブ列の左端にまとまり、まとめて閉じる操作と ⌘W では
    /// 閉じない。窓セッション（`pinned_files`）に残る（`editor_area/pins.rs`）。
    pinned: bool,
    /// プレビュータブ（O26）。次にプレビューで開いたファイルがこのタブを置き換える。編集・
    /// ダブルクリック・ピン留め・普通に開き直すと外れる（`editor_area/preview_tabs.rs`）。
    preview: bool,
}

impl EditorTab {
    /// エディタタブなら [`EditorView`]（画像・PDF タブは None）。編集/LSP/保存系の呼び出し側は
    /// この Option で自然に表示専用タブを素通りする。
    pub(crate) fn editor(&self) -> Option<&Entity<EditorView>> {
        match &self.content {
            TabContent::Editor { editor, .. } => Some(editor),
            TabContent::Image(_)
            | TabContent::Pdf(_)
            | TabContent::Review(_)
            | TabContent::Web { .. }
            | TabContent::Terminal { .. } => None,
        }
    }

    /// PDF タブならその [`PdfView`]。ネイティブ子ビューの可視性同期の対象を拾う口。
    pub(crate) fn pdf(&self) -> Option<&Entity<PdfView>> {
        match &self.content {
            TabContent::Pdf(view) => Some(view),
            TabContent::Editor { .. }
            | TabContent::Image(_)
            | TabContent::Review(_)
            | TabContent::Web { .. }
            | TabContent::Terminal { .. } => None,
        }
    }

    /// Web タブならその [`WebPreviewView`]（可視性同期・キーフォーカス・ツールバー操作の口）。
    pub(crate) fn web(&self) -> Option<&Entity<WebPreviewView>> {
        match &self.content {
            TabContent::Web { view, .. } => Some(view),
            TabContent::Editor { .. }
            | TabContent::Image(_)
            | TabContent::Pdf(_)
            | TabContent::Review(_)
            | TabContent::Terminal { .. } => None,
        }
    }

    /// 端末タブならその [`TerminalView`] と、session の `terminal_dock` での id（O24）。
    pub(crate) fn terminal(&self) -> Option<(&Entity<TerminalView>, u64)> {
        match &self.content {
            TabContent::Terminal { view, session, .. } => Some((view, *session)),
            TabContent::Editor { .. }
            | TabContent::Image(_)
            | TabContent::Pdf(_)
            | TabContent::Review(_)
            | TabContent::Web { .. } => None,
        }
    }

    /// 端末タブか（ファイルではない＝⌘P の最近・パスの操作・タブ復元から外す）。
    pub(crate) fn is_terminal(&self) -> bool {
        matches!(self.content, TabContent::Terminal { .. })
    }

    /// タブ切替・タブを閉じた後のフォーカス移譲先。
    pub(crate) fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.content {
            TabContent::Editor { editor, .. } => editor.read(cx).focus_handle(cx),
            TabContent::Image(view) => view.read(cx).focus_handle(cx),
            TabContent::Pdf(view) => view.read(cx).focus_handle(cx),
            TabContent::Review(view) => view.read(cx).focus_handle(cx),
            TabContent::Web { view, .. } => view.read(cx).focus_handle(cx),
            TabContent::Terminal { view, .. } => view.read(cx).focus_handle(),
        }
    }

    /// 変更レビューのタブか（タブ名・タブメニューの出し分け）。
    pub(crate) fn is_review(&self) -> bool {
        matches!(self.content, TabContent::Review(_))
    }

    /// 未保存変更ドット（画像・PDF タブは常に false）。
    pub(crate) fn is_dirty(&self, cx: &App) -> bool {
        self.editor()
            .map(|editor| editor.read(cx).buffer().is_dirty())
            .unwrap_or(false)
    }

    /// ペイン本体の要素（主ペイン / 編隊の Editor 面で共用）。
    pub(crate) fn content_element(&self) -> gpui::AnyElement {
        match &self.content {
            TabContent::Editor { editor, .. } => editor
                .clone()
                .cached(StyleRefinement::default().size_full())
                .into_any_element(),
            TabContent::Image(view) => view
                .clone()
                .cached(StyleRefinement::default().size_full())
                .into_any_element(),
            TabContent::Pdf(view) => view
                .clone()
                .cached(StyleRefinement::default().size_full())
                .into_any_element(),
            TabContent::Review(view) => view
                .clone()
                .cached(StyleRefinement::default().size_full())
                .into_any_element(),
            TabContent::Web { view, .. } => view
                .clone()
                .cached(StyleRefinement::default().size_full())
                .into_any_element(),
            TabContent::Terminal { view, .. } => view
                .clone()
                .cached(StyleRefinement::default().size_full())
                .into_any_element(),
        }
    }
}

/// ドラッグ中のエディタタブ（Chrome 風並べ替えのゴースト。`agent_panel` の DraggedThreadTab と同型）。
#[derive(Clone)]
struct DraggedEditorTab {
    index: usize,
    name: SharedString,
    theme: Theme,
}

impl Render for DraggedEditorTab {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(12.))
            .py(px(4.))
            .rounded(px(6.))
            .bg(self.theme.bg2)
            .border_1()
            .border_color(self.theme.border)
            .text_size(px(12.))
            .text_color(self.theme.fg0)
            .child(self.name.clone())
    }
}
/// レール項目の右クリックメニュー（色スウォッチ + 新規窓 / レールから外す / worktree・ブランチ削除・M10-2）。
struct RailMenuState {
    /// 対象プロジェクトのレール index。
    project_index: usize,
    /// ポップオーバー表示位置（右クリック位置）。
    position: Point<gpui::Pixels>,
}

/// エディタタブの右クリックメニュー（Finder で表示 / 既定アプリ / パスコピー / 閉じる系）。
/// タブ = ファイルの居場所なので、エクスプローラを開かずに OS 側へ橋渡しできる導線を置く。
struct TabMenuState {
    /// 対象タブの `tabs` 添字。
    index: usize,
    /// ポップオーバー表示位置（右クリック位置）。
    position: Point<gpui::Pixels>,
}

/// 編隊セルの ⋯ メニュー（2026-07-27）。「× を押しても消えない」「消すのと画面から外すの違いが
/// 分からない」への回答 — **同じ場所に全段を並べ、各行に「何が残るか」を書く**。
struct FleetCellMenuState {
    /// 対象セルの `fleet_cells` 添字。
    cell: usize,
    position: Point<gpui::Pixels>,
}

/// ⌘F バッファ内検索の表示上限。これを超えるマッチは n/m に「+」を付けて数えない
/// （全置換は打ち切らず全件を対象にする）。
const BUFFER_SEARCH_MAX: usize = 20_000;

/// ⌘F バーの入力欄の字の大きさ（件数・プレースホルダと同じ 12px）。
const BUFFER_SEARCH_FONT_SIZE: f32 = 12.0;

/// ⌘F バッファ内検索/置換バーの状態（アクティブタブのエディタに対して働く・M10）。
/// マッチ列はエディタ毎の状態なので、タブ/プロジェクト切替では畳む（持ち越さない）。
pub(crate) struct BufferSearchState {
    query: String,
    replace: String,
    case_sensitive: bool,
    is_regex: bool,
    /// 置換行を表示しているか（⌥⌘F / ▸クリックで開く）。
    show_replace: bool,
    /// タイプ先が置換フィールドか（Tab / フィールドクリックで切替）。
    editing_replace: bool,
    /// 現在のマッチ列（byte レンジ・start 昇順・最大 [`BUFFER_SEARCH_MAX`] 件）。
    matches: Vec<std::ops::Range<usize>>,
    /// 上限で打ち切られたか（n/m に「+」を付ける）。
    truncated: bool,
    /// 現在マッチ（`matches` 内の添字）。
    current: usize,
    /// 直近クエリのコンパイルエラー（正規表現の誤り等）。
    error: Option<SharedString>,
    /// この (バッファ version, クエリ, 大小, 正規表現) で計算済み。
    /// エディタの observe は blink 等でも発火するため、これで再計算を止める。
    computed_for: Option<(u64, String, bool, bool)>,
    /// ⌘F を開いた時点の位置（Esc で戻す）。
    saved_position: PositionSnapshot,
    /// 検索語 / 置換の入力欄（IME の正しい `EditorView::plain`・端末の ⌘F バーと同じ作り）。
    /// `query` / `replace` はこの写しで、変換中は確定するまで前の語のまま。
    query_input: Entity<EditorView>,
    replace_input: Entity<EditorView>,
    /// 入力欄の購読（打つたびに探す・⏎・フォーカスで編集先を切替）。閉じると一緒に落ちる。
    _subscriptions: Vec<Subscription>,
}

// ── LSP 補完ポップアップ（M7） ──

/// 補完の 1 候補。
struct CompletionItem {
    label: SharedString,
    /// 挿入テキスト（textEdit.newText → insertText → label）。
    insert_text: String,
    detail: Option<SharedString>,
    /// 種別の短い記号（fn/struct/let 等）。
    kind: SharedString,
    /// 入れた後のキャレット（`insert_text` の中の byte 位置・`None` = 末尾）。スラッシュメニューの
    /// 形（コードの囲みの中など）だけが使う。
    caret: Option<usize>,
}

/// 補完ポップアップ（オーバーレイ）。エディタのキャレット直下に出す。フォーカスを取り上下/確定/中止を受ける。
/// 印字キーは type-through（エディタへ挿入 → prefix で**クライアント側絞り込み**・LSP 再要求なし）。
pub(crate) struct CompletionState {
    /// LSP が返した全候補（絞り込み前）。
    items: Vec<CompletionItem>,
    /// 現在の絞り込みプレフィクス（キャレット前の識別子。タイプで伸びる）。
    prefix: String,
    /// 絞り込み後リスト内の選択位置。
    selected: usize,
    position: Point<gpui::Pixels>,
    focus: FocusHandle,
    /// Markdown のスラッシュメニュー（O29）: 確定で行頭の `/` ごと置き換える。
    slash: bool,
}

impl CompletionState {
    /// prefix で絞り込んだ候補の添字列（`items` へのインデックス）。
    fn filtered(&self) -> Vec<usize> {
        filter_completion_indices(&self.items, &self.prefix)
    }
}

/// 候補を prefix（大小無視の前方一致）で絞り込み、残った候補の添字列を返す。
fn filter_completion_indices(items: &[CompletionItem], prefix: &str) -> Vec<usize> {
    if prefix.is_empty() {
        return (0..items.len()).collect();
    }
    let needle = prefix.to_lowercase();
    (0..items.len())
        .filter(|&index| items[index].label.to_lowercase().starts_with(&needle))
        .collect()
}

/// タイプされたテキストが補完の自動トリガに当たるか（M10）。
/// `before` はキャレット直前のテキスト（挿入後・2 バイトあれば十分）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompletionTrigger {
    /// 識別子文字（絞り込み継続 or 新語でポップアップ）。
    Identifier,
    /// `.` / `::`（メンバ/パス補完を新規要求）。
    Fresh,
    /// トリガしない（ポップアップが開いていれば閉じる）。
    None,
}

/// ⌘I インライン編集（M12-8）。選択+指示 → `claude -p` で書き換え → その場 diff → accept/reject。
/// チャット（スレッド）へ行かない最短経路。ai_commit_message と同じ「CLI に流す」型。
pub(crate) struct InlineEditState {
    /// 指示の入力値。
    instruction: String,
    focus: FocusHandle,
    /// 何を書き換えるか（エディタの範囲 / ターミナルのコマンド生成）。
    target: InlineEditTarget,
    /// 生成中（`claude -p` 実行中）。
    busy: bool,
    /// 生成結果（Some = プレビュー + accept/reject 表示）。
    proposal: Option<String>,
    /// 世代（Esc 後に届いた古い結果を捨てる）。
    generation: u64,
    /// 失敗メッセージ（claude 未導入など）。
    error: Option<String>,
}

/// ⌘I の対象（M12-8）。エディタとターミナルで同型の体験にする。
enum InlineEditTarget {
    /// エディタの選択範囲を書き換える。
    Editor {
        /// 対象のバイト範囲（開いた時点の選択。適用まで不変とみなし、version で守る）。
        range: Range<usize>,
        /// 対象の旧テキスト。
        old_text: String,
        /// 開いた時点のバッファ version（適用時に不一致なら破棄 = 安全側）。
        buffer_version: u64,
    },
    /// 自然言語 → シェルコマンド 1 行を生成し、ターミナル入力行へ挿入（実行はユーザーの Enter）。
    Terminal,
}

/// ⌘I の diff プレビュー行（unified diff からファイルヘッダを除き、長い時は中央を省略）。
/// ハンク境界 `@@` は「···」に置き換える（行番号は「その場」プレビューでは意味が薄い）。
fn inline_edit_diff_lines(old_text: &str, new_text: &str, max_lines: usize) -> Vec<String> {
    let Some(diff) = project::unified_diff_texts(old_text, new_text, "inline") else {
        return vec![i18n::t!("inline.no_change").to_string()];
    };
    let lines: Vec<String> = diff
        .lines()
        .filter(|line| !(line.starts_with("---") || line.starts_with("+++")))
        .map(|line| {
            if line.starts_with("@@") {
                "···".to_string()
            } else {
                line.to_string()
            }
        })
        .collect();
    if lines.is_empty() {
        return vec![i18n::t!("inline.no_change").to_string()];
    }
    if lines.len() <= max_lines {
        return lines;
    }
    let head = max_lines / 2;
    let tail = max_lines - head - 1;
    let mut out: Vec<String> = lines[..head].to_vec();
    out.push(format!("··· (+{})", lines.len() - head - tail));
    out.extend_from_slice(&lines[lines.len() - tail..]);
    out
}

/// 自動アップデートの段階（M13）。statusbar チップの表示を兼ねる。
#[derive(Clone, Copy, PartialEq)]
enum UpdateState {
    /// 新版あり（クリックで更新開始）。
    Available,
    /// ダウンロード + 検証 + 差し替え中（進みは背景から届く・チップに進捗バー）。
    Installing(updater::UpdateProgress),
    /// 差し替え済み（クリックで再起動）。
    Ready,
}

/// 更新中チップ / About の 1 行に出す文言（段階ごと）。
fn update_progress_label(progress: updater::UpdateProgress) -> String {
    match progress {
        updater::UpdateProgress::Downloading {
            fraction: Some(fraction),
        } => i18n::t!(
            "update.downloading",
            "percent" => ((fraction * 100.0).round() as u32).to_string()
        ),
        updater::UpdateProgress::Downloading { fraction: None } => i18n::t!("update.installing"),
        updater::UpdateProgress::Verifying => i18n::t!("update.verifying"),
        updater::UpdateProgress::Replacing => i18n::t!("update.replacing"),
    }
}

/// 進捗バーの埋まり具合（0.0..=1.0）。検証・差し替えは DL 済みなので満杯で見せる。
fn update_progress_fraction(progress: updater::UpdateProgress) -> f32 {
    match progress {
        updater::UpdateProgress::Downloading { fraction } => fraction.unwrap_or(0.0),
        updater::UpdateProgress::Verifying | updater::UpdateProgress::Replacing => 1.0,
    }
}

/// ⌘. code actions のポップアップ（M11）。補完と同型（フォーカスを取り上下/Enter/Esc）。
pub(crate) struct CodeActionsState {
    /// (タイトル, アクションの生 JSON)。
    items: Vec<(SharedString, serde_json::Value)>,
    selected: usize,
    position: Point<gpui::Pixels>,
    focus: FocusHandle,
}

/// hover ポップアップ（LSP `textDocument/hover` の結果・M10）。フォーカスは取らない。
pub(crate) struct HoverState {
    /// プレーン表示する行（markdown はコードフェンス行だけ落とした素通し）。
    lines: Vec<SharedString>,
    /// 表示アンカー（dwell したマウス位置 / キャレット位置）。
    position: Point<gpui::Pixels>,
}

fn classify_completion_trigger(typed: &str, before: &str) -> CompletionTrigger {
    let Some(last) = typed.chars().last() else {
        return CompletionTrigger::None;
    };
    if last.is_ascii_alphanumeric() || last == '_' {
        return CompletionTrigger::Identifier;
    }
    if last == '.' {
        return CompletionTrigger::Fresh;
    }
    // `::` = 直前 2 文字が "::"（1 個目の `:` では出さない）。
    if last == ':' && before.ends_with("::") {
        return CompletionTrigger::Fresh;
    }
    CompletionTrigger::None
}

/// LSP の CompletionItemKind を短い記号へ（表示用）。
fn completion_kind_label(kind: Option<u64>) -> &'static str {
    // https://microsoft.github.io/language-server-protocol/specifications/specification-current/#completionItemKind
    match kind {
        Some(2) | Some(3) => "fn",    // Method / Function
        Some(5) => "field",           // Field
        Some(6) => "let",             // Variable
        Some(7) | Some(22) => "type", // Class / Struct
        Some(8) => "trait",           // Interface
        Some(9) => "mod",             // Module
        Some(14) => "kw",             // Keyword
        Some(21) => "const",          // Constant
        _ => "•",
    }
}

/// LSP の completion 結果（Array or List）を候補列へ。
fn parse_completion_items(value: &serde_json::Value) -> Vec<CompletionItem> {
    let array = if value.is_array() {
        value.as_array()
    } else {
        value.get("items").and_then(|items| items.as_array())
    };
    let Some(array) = array else {
        return Vec::new();
    };
    array
        .iter()
        .filter_map(|item| {
            let label = item.get("label")?.as_str()?.to_string();
            // 挿入テキスト: textEdit.newText → insertText → label。
            let insert_text = item
                .get("textEdit")
                .and_then(|edit| edit.get("newText"))
                .and_then(|text| text.as_str())
                .or_else(|| item.get("insertText").and_then(|text| text.as_str()))
                .unwrap_or(&label)
                .to_string();
            let detail = item
                .get("detail")
                .and_then(|detail| detail.as_str())
                .map(|detail| SharedString::from(detail.to_string()));
            let kind = SharedString::from(completion_kind_label(
                item.get("kind").and_then(serde_json::Value::as_u64),
            ));
            Some(CompletionItem {
                label: SharedString::from(label),
                insert_text,
                detail,
                kind,
                caret: None,
            })
        })
        .take(60)
        .collect()
}

/// LSP Location[] を検索パネルの [`search::FileMatch`] 群へ（プレビュー行はファイルを読んで作る）。
fn locations_to_file_matches(host: &dyn Host, value: &serde_json::Value) -> Vec<search::FileMatch> {
    let Some(array) = value.as_array() else {
        return Vec::new();
    };
    // path → (line, start_char, end_char)
    let mut by_file: Vec<(PathBuf, Vec<(u32, u32, u32)>)> = Vec::new();
    for location in array {
        let Some(uri) = location.get("uri").and_then(|uri| uri.as_str()) else {
            continue;
        };
        let Some(path) = lang::lsp::uri_to_path(uri) else {
            continue;
        };
        let (Some(line), Some(start_char), Some(end_char)) = (
            location
                .pointer("/range/start/line")
                .and_then(|v| v.as_u64()),
            location
                .pointer("/range/start/character")
                .and_then(|v| v.as_u64()),
            location
                .pointer("/range/end/character")
                .and_then(|v| v.as_u64()),
        ) else {
            continue;
        };
        match by_file.iter_mut().find(|(existing, _)| existing == &path) {
            Some((_, hits)) => hits.push((line as u32, start_char as u32, end_char as u32)),
            None => by_file.push((
                path,
                vec![(line as u32, start_char as u32, end_char as u32)],
            )),
        }
    }
    let mut results = Vec::new();
    for (path, mut hits) in by_file {
        hits.sort_unstable();
        let lines: Vec<String> = host
            .read_file(&path)
            .ok()
            .and_then(|content| String::from_utf8(content.bytes).ok())
            .map(|text| text.lines().map(str::to_string).collect())
            .unwrap_or_default();
        let matches = hits
            .into_iter()
            .map(|(line, start_char, end_char)| {
                let line_text = lines.get(line as usize).cloned().unwrap_or_default();
                // UTF-16 char → 行内 byte。
                let to_byte = |character: u32| -> usize {
                    let mut utf16 = 0usize;
                    for (offset, c) in line_text.char_indices() {
                        if utf16 >= character as usize {
                            return offset;
                        }
                        utf16 += c.len_utf16();
                    }
                    line_text.len()
                };
                let column = to_byte(start_char);
                let end = to_byte(end_char).max(column);
                search::Match {
                    line: line as usize,
                    column,
                    byte_range: 0..(end - column), // 長さだけ使われる（強調幅）
                    line_text,
                }
            })
            .collect();
        results.push(search::FileMatch { path, matches });
    }
    results
}

/// `.necoder/settings.json` から読むプロジェクトの見た目（M12-11 / 画像アイコンは 2026-08-30）。
#[derive(Default)]
pub(crate) struct ProjectIdentity {
    pub(crate) color: Option<Hsla>,
    /// 絵文字アイコン（テキストとして描く）。
    pub(crate) icon: Option<SharedString>,
    /// 画像アイコン（レールに `img` で描く）。settings の `icon` が画像パスの場合と、
    /// 規約の `.necoder/icon.png` 自動検出の両方がここに入る。
    pub(crate) icon_image: Option<PathBuf>,
}

/// `.necoder/settings.json` の `color`（"#rrggbb"）と `icon`（絵文字 or 画像パス・UI-SPEC §3）を
/// 読む。`icon` は**実在する画像ファイルを指せば画像**・そうでなければ絵文字扱い。settings に
/// 指定が無くても `.necoder/icon.png`（規約パス）があれば画像アイコンにする。
/// リモートプロジェクトはローカル fs に無いので全て None（モノグラムへ・従来どおり）。
fn read_project_identity(root: &Path) -> ProjectIdentity {
    let mut identity = ProjectIdentity::default();
    if let Ok(text) = std::fs::read_to_string(root.join(".necoder/settings.json")) {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
            identity.color = value
                .get("color")
                .and_then(|color| color.as_str())
                .and_then(parse_hex_color);
            if let Some(icon) = value
                .get("icon")
                .and_then(|icon| icon.as_str())
                .filter(|icon| !icon.is_empty())
            {
                match resolve_icon_image(root, icon) {
                    Some(path) => identity.icon_image = Some(path),
                    None => identity.icon = Some(SharedString::from(icon.to_string())),
                }
            }
        }
    }
    // 規約パス: 何も指定が無ければ `.necoder/icon.<ext>` を拾う（置くだけで効く）。
    if identity.icon.is_none() && identity.icon_image.is_none() {
        identity.icon_image = ICON_IMAGE_EXTENSIONS
            .iter()
            .map(|ext| root.join(".necoder").join(format!("icon.{ext}")))
            .find(|path| path.is_file());
    }
    identity
}

/// `img()`（image crate デコード）で描けるラスタ拡張子。svg はテキスト色系の描画経路が別なので対象外。
const ICON_IMAGE_EXTENSIONS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];

/// settings の `icon` 文字列を画像パスとして解決する（相対はプロジェクト root 基準）。
/// ラスタ画像の実在ファイルでなければ None（＝絵文字として扱う）。
fn resolve_icon_image(root: &Path, icon: &str) -> Option<PathBuf> {
    let has_image_extension = Path::new(icon)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ICON_IMAGE_EXTENSIONS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(ext))
        });
    if !has_image_extension {
        return None;
    }
    let candidate = if Path::new(icon).is_absolute() {
        PathBuf::from(icon)
    } else {
        root.join(icon)
    };
    candidate.is_file().then_some(candidate)
}

/// "#rrggbb" → Hsla。
fn parse_hex_color(hex: &str) -> Option<Hsla> {
    let hex = hex.strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let value = u32::from_str_radix(hex, 16).ok()?;
    let r = ((value >> 16) & 0xff) as f32 / 255.0;
    let g = ((value >> 8) & 0xff) as f32 / 255.0;
    let b = (value & 0xff) as f32 / 255.0;
    // RGB → HSL（gpui は hsla）。
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let lightness = (max + min) / 2.0;
    let delta = max - min;
    let saturation = if delta == 0.0 {
        0.0
    } else {
        delta / (1.0 - (2.0 * lightness - 1.0).abs())
    };
    let hue = if delta == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / delta).rem_euclid(6.0) / 6.0
    } else if max == g {
        ((b - r) / delta + 2.0) / 6.0
    } else {
        ((r - g) / delta + 4.0) / 6.0
    };
    Some(gpui::hsla(hue, saturation, lightness, 1.0))
}

/// 2 色がほぼ同じか（HSLA 各成分を小さな誤差で比較）。レールの色衝突判定に使う。
fn colors_close(a: Hsla, b: Hsla) -> bool {
    const EPSILON: f32 = 0.01;
    (a.h - b.h).abs() < EPSILON
        && (a.s - b.s).abs() < EPSILON
        && (a.l - b.l).abs() < EPSILON
        && (a.a - b.a).abs() < EPSILON
}

/// スロットを `removed` でレールから外した後の active index（`new_len` = 外した後の projects 数・>=1 前提）。
/// active より前を消せば 1 つ前へ・後ろを消せば不変・active 自身を消せば同 index（末尾なら 1 つ前）。
fn active_index_after_removal(active: usize, removed: usize, new_len: usize) -> usize {
    if active > removed {
        active - 1
    } else if active == removed {
        active.min(new_len - 1)
    } else {
        active
    }
}

/// 通常の rail 切替で変更してよいのは active index だけ。
/// 同じ index と範囲外は no-op とし、session 配列には触れない。
fn active_index_after_switch(
    active: usize,
    requested: usize,
    project_count: usize,
) -> Option<usize> {
    (requested < project_count && requested != active).then_some(requested)
}

// ── Workspace 本体 ──

/// worktree / TaskSpace の安定 ID。レール添字や画面上のセル位置を永続 ID に使わない。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SpaceId(String);

impl SpaceId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn for_worktree(worktree: &Worktree) -> Self {
        Self(project::stable_worktree_id_on(
            worktree.host().as_ref(),
            worktree.root(),
        ))
    }
}

/// Task lifecycle と space 種別の単一定義は storage crate（FLEET-CONTROL-PLAN P0）。
/// GUI / CLI / MCP が同じ enum を共有し、ここでは再輸出だけする。
pub use storage::{SpaceKind, TaskPhase};

/// 1 worktree に紐づく Fleet の作業単位。通常 View では単なる project session として使え、
/// Fleet では task / review / integration の状態を持つ。
#[derive(Clone, Debug)]
pub struct TaskSpace {
    pub id: SpaceId,
    pub repository_id: String,
    pub title: SharedString,
    /// Integration（統合先の本流）か Task（隔離 worktree）か。phase とは別軸。
    pub kind: SpaceKind,
    pub phase: TaskPhase,
    pub base_oid: Option<String>,
    pub head_oid: Option<String>,
    pub result_summary: Option<SharedString>,
    pub created_at_ms: i64,
    /// linked worktree か（メインの作業ツリーでない）。統合先の `⌂` はメインの作業ツリーを選ぶ
    /// （O21・同じリポジトリの `task/` でない linked worktree を統合先に取り違えない）。
    pub linked: bool,
    /// この Task を切った元の Task（O21・A07・親子）。起点に別の Task のブランチを選んで作った時に
    /// 入る。台帳（`task_parents`）が正で、復元で重ねる。
    pub parent: Option<SpaceId>,
    /// Captain の分解案を承認して作った Task か（サイドバー行の `⚑` 帰属・FLEET-V2 §5.2）。
    /// 台帳の `captain_task` から起動時に戻す。
    pub captain_origin: bool,
}

/// worktree について git に聞く事実（[`TaskSpace`] の素）。読むのは I/O なので背景で行う。
pub(crate) struct WorktreeGitFacts {
    repository_id: String,
    head: Option<String>,
    linked: bool,
    /// Task のブランチ（`task/*`・指定されていればそれ）。
    branch: Option<String>,
}

impl WorktreeGitFacts {
    /// **I/O あり**（SSH 先なら往復）。UI スレッドで呼ばない。
    pub(crate) fn read(host: &dyn host::Host, root: &Path, branch: Option<&str>) -> Self {
        let repository_id = project::repository_id_on(host, root);
        let head = project::git_head_oid_on(host, root);
        // `task/*` の自動判定は linked worktree に限る。本体チェックアウトでエージェントが一時的に
        // `task/*` を checkout しただけで Task 扱い＝レールから消え、＋ で開き直しても隠れた枠へ
        // 切り替わるだけになっていた（2026-09-26 ユーザー報告）。
        // linked か は統合先の選び方（`linked`）にも使うので 1 回だけ聞く。
        let linked = project::is_linked_worktree_on(host, root);
        let branch = branch.map(str::to_string).or_else(|| {
            linked
                .then(|| project::git_current_branch_on(host, root))
                .flatten()
                .filter(|branch| branch.starts_with("task/"))
        });
        Self {
            repository_id,
            head,
            linked,
            branch,
        }
    }
}

impl TaskSpace {
    fn is_integration(&self) -> bool {
        self.kind == SpaceKind::Integration
    }

    /// この Task の変更を見る時の比較相手。Task を切った時点の commit（`base_oid`）と比べる＝
    /// エージェントがコミット済みの変更も出る（HEAD と比べると消える）。base を持たない枠
    /// （統合先・復元前）は HEAD。Fleet の「変更」から diff を開く時はこれを渡す。
    pub fn diff_base(&self) -> project::DiffBase {
        self.base_oid
            .clone()
            .map_or(project::DiffBase::Head, project::DiffBase::Commit)
    }

    /// 接続せずに組む（起動時の復元用）。`id` は host id と root のハッシュだけで決まる純粋関数
    /// なので、ここで**正しい値**が入る。storage の鍵はこの id なのでスレッド復元もずれない。
    ///
    /// git に聞かないと分からない項目（repository_id / HEAD / task ブランチ判定）は、
    /// 繋がってから [`Workspace::hydrate_restored_projects`] が入れ直す。それまでは
    /// Integration 扱い＝Task の lifecycle 操作が出ない側に倒しておく。
    fn for_restored_worktree(worktree: &Worktree) -> Self {
        Self {
            id: SpaceId::for_worktree(worktree),
            repository_id: String::new(),
            title: SharedString::from(worktree.name()),
            kind: SpaceKind::Integration,
            phase: TaskPhase::Planned,
            base_oid: None,
            head_oid: None,
            result_summary: None,
            created_at_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_millis() as i64)
                .unwrap_or(0),
            linked: false,
            parent: None,
            captain_origin: false,
        }
    }

    /// **I/O あり**（git に 4 回聞く・SSH 先なら往復）。remote の worktree では UI スレッドで呼ばず、
    /// 背景で [`WorktreeGitFacts::read`] してから [`Self::from_git_facts`] する。
    fn for_worktree(worktree: &Worktree, branch: Option<&str>) -> Self {
        let facts = WorktreeGitFacts::read(worktree.host().as_ref(), worktree.root(), branch);
        Self::from_git_facts(worktree, facts)
    }

    /// [`WorktreeGitFacts::read`]（背景で読んだ git の事実）から組み立てる。I/O は無い＝UI スレッドでよい。
    fn from_git_facts(worktree: &Worktree, facts: WorktreeGitFacts) -> Self {
        let WorktreeGitFacts {
            repository_id,
            head,
            linked,
            branch: detected_branch,
        } = facts;
        let is_task = detected_branch.is_some();
        let title = detected_branch
            .as_deref()
            .map(|branch| {
                let title = branch
                    .strip_prefix("task/")
                    .unwrap_or(branch)
                    .replace(['-', '_'], " ");
                if title.chars().all(|character| character.is_ascii_digit()) {
                    format!("Task {title}")
                } else {
                    title
                }
            })
            .unwrap_or_else(|| worktree.name());
        Self {
            id: SpaceId::for_worktree(worktree),
            repository_id,
            title: SharedString::from(title),
            kind: if is_task {
                SpaceKind::Task
            } else {
                SpaceKind::Integration
            },
            phase: TaskPhase::Planned,
            base_oid: is_task.then(|| head.clone()).flatten(),
            head_oid: head,
            result_summary: None,
            created_at_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_millis() as i64)
                .unwrap_or(0),
            linked,
            parent: None,
            captain_origin: false,
        }
    }

    /// 台帳（`task_spaces`）の中身を重ねる。lifecycle は台帳が正・kind は worktree の現実（branch 接頭辞）が正。
    /// ただし Fleet で取り込んだ linked worktree（`task/` でないブランチ）は台帳の Task を正にする（O21・再起動で
    /// 統合先扱いへ戻さない）。メインの作業ツリーは Task にしない。
    /// repository_id も worktree の現実（git の common dir）が正。台帳の値は git にまだ聞いていない
    /// （空の）間だけ使う。古い形式（`.git` 無し）の値が台帳に残ると、本体と Task が別リポジトリに
    /// 分かれて系譜に載らなくなる（2026-10-03 ユーザー報告）。返り値 = 台帳を書き直すべきか。
    fn overlay_stored(&mut self, record: &storage::TaskSpaceRecord) -> bool {
        if record.kind == SpaceKind::Task && self.linked {
            self.kind = SpaceKind::Task;
        }
        let stale_repository =
            !self.repository_id.is_empty() && self.repository_id != record.repository_id;
        if self.repository_id.is_empty() {
            self.repository_id = record.repository_id.clone();
        }
        self.title = SharedString::from(record.title.clone());
        self.phase = record.phase;
        self.base_oid = record.base_oid.clone();
        self.head_oid = record.head_oid.clone();
        self.result_summary = record.result_summary.clone().map(SharedString::from);
        self.created_at_ms = record.created_at;
        self.parent = record.parent.clone().map(SpaceId);
        stale_repository
    }

    fn to_record(&self, slot: &ProjectSlot) -> storage::TaskSpaceRecord {
        storage::TaskSpaceRecord {
            id: self.id.0.clone(),
            repository_id: self.repository_id.clone(),
            root: slot.worktree.root().to_path_buf(),
            branch: slot.branch.clone().or_else(|| slot.worktree_branch.clone()),
            title: self.title.to_string(),
            kind: self.kind,
            phase: self.phase,
            base_oid: self.base_oid.clone(),
            head_oid: self.head_oid.clone(),
            result_summary: self.result_summary.as_ref().map(ToString::to_string),
            depends_on: Vec::new(), // 依存の正は台帳（task_deps）。GUI メモリ側は持たない（P6）
            parent: self.parent.as_ref().map(|parent| parent.0.clone()),
            created_at: self.created_at_ms,
            updated_at: self.created_at_ms,
        }
    }
}

/// 編隊グリッドの 1 surface。ACP/端末はそれぞれ独立した実体を参照する。
/// Task は初期パネル。追加パネルも ProjectSession が所有し、配置変更で会話を作り直さない。
/// Editor/Diff/Tests は 2026-07-24 に ＋ タイルの入口から外した（＋ = エージェント 1 択へ単純化）。
/// 機能は残す（後で控えめな入口から再接続する）ため dead_code を許す。
#[derive(Clone, PartialEq)]
#[allow(dead_code)]
pub(crate) enum FleetPane {
    Task {
        space: SpaceId,
    },
    Agent {
        space: SpaceId,
        panel: Entity<AgentPanel>,
    },
    Shell {
        space: SpaceId,
        id: u64,
    },
    Terminal {
        space: SpaceId,
    },
    Editor {
        space: SpaceId,
    },
    Diff {
        space: SpaceId,
    },
    Tests {
        space: SpaceId,
    },
    /// ブリッジ（統合先のカード）のサイドペイン: 編隊図（ハブ / 扇形 / ツリー / カード）。
    Formation {
        space: SpaceId,
    },
    /// ブリッジのサイドペイン: Captain の采配ログ。
    CaptainLog {
        space: SpaceId,
    },
}

/// 系譜グラフの表示（M14 #4）。扇形＝base から放射状に分岐 / ツリー＝上から下へ枝分かれ /
/// カード＝base→曲線→読めるカード / ハブ＝中央=リポジトリのハブ&スポーク。ヘッダのスイッチャーで切替。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum GraphView {
    Fan,
    Tree,
    Card,
    Hub,
}

/// 編隊下段のタブ（2026-07-27）。ニュース＝task_events の鏡 / ターミナル＝アクティブ Task の実シェル。
/// 「ニュースは良いが、そこでターミナルも開きたい」というユーザー要望に対する最小の形 —
/// 面を増やさず、同じ 1 枚の高さを 2 つの用途で共有する（VSCode の下ドックと同じ考え方）。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum FleetBottomView {
    News,
    Terminal,
}

/// Task（worktree）の表示名をダブルクリックで改名している最中の入力欄。
/// **どこで編集中か**（herd 見出し / セルヘッダ）を持つのは、編隊モードでは herd サイドバーと
/// セルグリッドが同時に見えており、同じ入力欄 Entity を 2 箇所で描くと二重描画になるため。
/// `index` は改名対象の project（レール slot）index。改名は表示名（`TaskSpace.title`）だけを変え、
/// git ブランチ `task/<n>` や worktree フォルダはそのまま（表示と git 識別を分離）。
pub(crate) struct TaskRenaming {
    pub(crate) index: usize,
    pub(crate) site: RenameSite,
    pub(crate) editor: Entity<EditorView>,
}

/// 改名入力欄をどこに描くか。同じ入力欄 Entity の二重描画を避ける識別に使う。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RenameSite {
    /// herd（Fleet）サイドバーの Task 見出し。
    Herd,
    /// 編隊グリッドのセルヘッダのタイトル。
    Cell,
}

struct ChromeState {
    /// `sync_embedded_panels` が最後に適用した (埋め込みか, session 数)。毎 render の早期脱出用。
    embedded_synced: Option<(bool, usize)>,
    /// Task のターミナル（`TerminalDock` の名札）に振る通番。プロセス内で単調増加＝閉じた番号を使い回さない
    /// （`FleetPane::Shell { id }` が別の PTY を指さない）。PTY は再起動を越えないので保存しない。
    next_terminal_id: u64,
    show_left: bool,
    show_right: bool,
    show_bottom: bool,
    show_settings: bool,
    /// 左ドックを herd サイドバー（編隊・状態一覧・M14）に切替中か。todo/git と排他（explorer が既定）。
    show_herd: bool,
    /// 編隊モード（全画面 = herd + 系譜グラフ + グリッド + ニュース・M14）。通常ビューを置き換える。
    fleet_mode: bool,
    /// Chat の一覧の検索欄（IME の正しい `EditorView::plain`）。
    chat_search: Entity<EditorView>,
    /// Chat の一覧の行メニュー（右クリック）。
    chat_menu: Option<chat_view::ChatMenuState>,
    /// 消す前の確認（フォルダにファイルが残っているチャットの id）。
    chat_delete_confirm: Option<String>,
    /// 右のタブを合わせ済みのチャット id（見ているチャットが替わったことの検出用）。
    chat_shown: Option<String>,
    /// いま見ているチャットのスレッド色（`accent()` は `cx` を持たないのでここに控える）。
    chat_accent: Option<Hsla>,
    /// 復元: 最後に見ていたチャット。初めて Chat を開いた時に 1 度だけそこへ戻る。
    chat_restore: Option<String>,
    /// Chat の右で開いている Editor のスレッド（そのプロジェクトの Agent パネル。None = 閉）。
    /// Chat を離れずに進みを見る・承認する・返事を打つための窓（2026-11-12 本人要望）。
    chat_peek: Option<Entity<AgentPanel>>,
    /// 最後に触った面が右のスレッドか（⌘W の宛先。会話・成果物を押すと外れる）。
    chat_peek_active: bool,
    /// 右のスレッドからエディタ領域を使う操作（ファイル・diff・履歴・⤢）が来た: そのプロジェクトの
    /// Editor へ移ってから処理する。パネルのイベントには Window が無いので次の effect cycle で。
    pending_chat_peek_handoff: Option<Entity<AgentPanel>>,
    /// Chat の一覧の「エディタのスレッド」を畳んでいるか（この起動の間だけ）。
    chat_editor_threads_collapsed: bool,
    /// このターンでエージェントが触ると予告したファイル（ターン終了時に取り込む）。
    chat_touched: Vec<PathBuf>,
    /// 復元で Chat モードへ入る予約（window のある描画で消化）。
    pending_chat_mode: bool,
    /// 編隊グリッドのセル（mock の `.acell`・＋/× で増減・M14 #3）。**いまのリポジトリの分だけ**。
    fleet_cells: Vec<FleetPane>,
    /// ＋ Task ダイアログ（Some の間はモーダル・FLEET-V2 §4.1）。
    new_task: Option<new_task_dialog::NewTaskDialog>,
    /// 要対応に出している Captain の分解案（FLEET-V2 §5.5）。DB（`captain_proposals`）の鏡。
    captain_proposals: Vec<captain_proposals::CaptainProposal>,
    /// 承認待ちの要求への Captain の推薦（FLEET-V2 §5.5 の末尾）。どの Task の、どの要求への推薦かと一緒に
    /// 画面の上にだけ持つ（承認待ちと同じく再起動を越えない）。
    captain_recommendations: Vec<captain_recommendations::CaptainRecommendation>,
    /// いま Captain に渡している 1 通が含む台帳の末尾の通し番号（リポジトリ別）。Captain のターンが
    /// 終わったらこの位置まで「読んだ」と DB に書く（途中で落ちたら同じ出来事をもう一度渡す・§5.3）。
    captain_inflight: HashMap<String, i64>,
    /// 起こす要求を 2 秒まとめている最中のリポジトリ（同じ Task の連続遷移を 1 通に畳む）。
    captain_wake_scheduled: std::collections::HashSet<String>,
    /// 前回の会話の交代から Captain を起こした回数（リポジトリ別・§5.6）。
    captain_wakes_since_rotation: HashMap<String, u32>,
    /// 直近の采配（リポジトリ別・新しい方が末尾・最大 5 件）。会話の交代の後も前置きで続きを渡す（§5.9）。
    captain_recent: HashMap<String, std::collections::VecDeque<String>>,
    /// ブリッジの会話ペインに「Captain を任命する」面を出しているか（未任命で ⌘0 / ⚑ タブを押した時）。
    captain_appointing: bool,
    /// 舞台の列数 1..=3（⌘⇧1/2/3・§3.4）。幅が足りなければ描画時に落とす。
    stage_columns: usize,
    /// 中央の実幅（render で更新）。列数の上限 = 1 枚 420px を割らない範囲。
    stage_width: f32,
    /// ピンした Task（◫・左から並ぶ・最大 3）。選択中の Task は不足分として末尾に埋まる。
    stage_pinned: Vec<SpaceId>,
    /// Task カードごとに選んでいるタブ（スレッド / 変更 / ターミナル / ファイル）。
    stage_tabs: HashMap<SpaceId, FleetPane>,
    /// `fleet_cells` がどのリポジトリの編隊か（`ProjectSlot::repository_key`）。`None` = まだ配置していない。
    /// lanes からの自動配置を**もう済ませたか**の記録も兼ねる（2026-07-27）。旧実装は「空なら seed」
    /// だったので、最後の 1 枚を × で閉じた次のフレームに全セルが復活していた（ユーザー報告
    /// 「罰おしても消えない」）。空はユーザーが選んだ状態でもありうる ＝ 空かどうかで判断しない。
    fleet_repository: Option<String>,
    /// リポジトリを跨いだときに畳んでおく編隊（鍵 = `repository_key`）。戻ってきたら ＋/× の結果ごと
    /// 復元する（切替のたびに並べ直さない・閉じたセルは閉じたまま）。
    fleet_grids: HashMap<String, Vec<FleetPane>>,
    /// リポジトリの `git worktree list`（鍵 = `repository_key`・O21）。Fleet サイドバーの「外部の
    /// worktree」と「消えています」の元。Fleet を開いた時・レールを切り替えた時・worktree を作った /
    /// 消した後・窓が前に出た時に読み直す（ポーリングしない）。`None` = 読んでいる途中。
    fleet_worktrees: HashMap<String, Option<Vec<project::GitWorktree>>>,
    /// 「外部の worktree」を畳んでいるか（O21・見出しで切り替え）。
    hide_external_worktrees: bool,
    /// Fleet サイドバーの Task の絞り込み欄（O21・Task が多い時か、書いてある間だけ出す）。
    fleet_filter: Entity<EditorView>,
    /// 絞り込みの語の写し（空白だけ = 絞り込まない）。
    fleet_filter_query: String,
    /// Fleet サイドバーの Task の並べ方（O21・既定はレールの順）。
    fleet_sort: fleet_sidebar::FleetSort,
    /// Fleet サイドバーで ⌘ / ⇧ クリックで選んでいる Task（O21・押した順）。まとめて休ませる・
    /// 舞台に並べる・片付けへ渡す。普通のクリックで外れる。
    fleet_selection: Vec<SpaceId>,
    /// ⇧ クリックの範囲の起点（最後に ⌘ / ⇧ で押した Task）。
    fleet_selection_anchor: Option<SpaceId>,
    /// 取り込み中の worktree（レールに開いたら Task にする・O21）。
    adopt_as_task: std::collections::HashSet<PathBuf>,
    /// 準備に失敗して送れていない ＋ Task の依頼（O20）。「準備をやり直す」/「準備を飛ばして始める」で
    /// 送る。起動している間だけ（再起動したら Task の名前から書き直す）。
    pending_task_prompts: HashMap<SpaceId, String>,
    /// 上の依頼を送るエージェント（fan-out で選んだ物・無ければ既定・O23）。
    pending_task_agents: HashMap<SpaceId, String>,
    /// 上の依頼が Captain の分解案の行の委任文なら、その行の記録（R09）。依頼を送ったら行を成功に、
    /// Task を片付けたら行を閉じる。
    held_proposal_rows: HashMap<SpaceId, storage::ProposalRowRecord>,
    /// 統合の下見で競合した Task と、競合したファイル（O19）。Task の「次へ」が「競合を直させる」に
    /// なる。頼んだら外す（直った後の「統合」でまた下見する）。起動している間だけ。
    task_conflicts: HashMap<SpaceId, Vec<String>>,
    /// 統合先の手元の変更で統合を断った Task と、その理由の 1 行（ファイルの名指し・2026-10-03）。
    /// merge_ready の間、要対応カードに warn の行で出す。もう一度「統合」を押したら外す。起動している間だけ。
    task_integration_blocked: HashMap<SpaceId, SharedString>,
    /// 作成中の Task（worktree・準備スクリプトを流している間の行・O20）。作れなかった物は
    /// やり直すか閉じるまで残る。起動している間だけ。
    task_creations: Vec<task_creation::TaskCreation>,
    /// 上の行の通し番号（最後に振った物）。
    next_task_creation_id: u64,
    /// テスト: Captain の分解案の行がこの区切りに来たら、necoder が落ちたことにしてその回を止める
    /// （R09 の確かめ方。記録と git はその時点のまま残る）。
    #[cfg(test)]
    proposal_row_crash: Option<(
        captain_proposals::ProposalRowKey,
        captain_proposals::RowCheckpoint,
    )>,
    /// 管制タブのフォーカス（⏎ = キュー先頭へ・keymap context "FleetControl" の足場）。
    control_focus: FocusHandle,
    /// 編隊モードの herd で solo（Integration リポジトリ）のスレッド群を展開しているか。
    /// **既定 false = 畳む**（編隊では Task が主役・2026-07-24 ユーザー指摘）。見出しクリックで切替。
    herd_solo_expanded: bool,
    /// スレッド一覧を確認待ち（あなた待ち + 未確認）だけに絞っているか。
    herd_to_check: bool,
    /// Task の表示名をダブルクリックで改名中（herd 見出し / セルヘッダ）。スレッドタブの改名と同型。
    task_renaming: Option<TaskRenaming>,
    /// 端末のタブの改名（O24・ダブルクリック）。
    terminal_renaming: Option<terminal_rename::TerminalRenaming>,
    /// どこからでも呼べる端末（O24・C13）。初めて呼ぶまで無い（シェルを起こさない）。
    floating_terminal: Option<terminal_float::FloatingTerminal>,
    /// アクティブなエディタの衝突（O19・E05・版ごとに数え直す）。
    conflicts: Option<conflicts::ConflictCache>,
    /// 衝突を並べて見る 1 枚（開いている間だけ・O19）。
    conflict_view: Option<conflicts::ConflictView>,
    /// 窓を持たない経路（パネルのイベント）で開いた入力欄へ渡すフォーカス（`process_pending_shell_effects`）。
    focus_next_frame: Option<FocusHandle>,
    /// 設定の「選ぶ…」で頼まれた書体のピッカー（設定のキー・窓が要るので後処理で開く）。
    pending_font_picker: Option<&'static str>,
    /// 設定の「選ぶ…」で頼まれたシェルのピッカー（窓が要るので後処理で開く・O25）。
    pending_shell_picker: bool,
    /// 初回の案内を終えた: 使うエージェントがあれば、入力欄にフォーカスを置いたスレッドを用意する
    /// （窓が要るので効果の末尾で・UI-SPEC §12「オンボーディング」）。
    pending_first_thread: bool,
    /// ターミナルの「▾」で頼まれた「シェルを選んで新しく開く」のピッカー（頼んだドック・窓が要るので後処理）。
    pending_terminal_shell_menu: Option<Entity<terminal_view::TerminalDock>>,
    /// statusbar の項目の出し入れのメニュー（右クリックした所・O27）。
    statusbar_menu: Option<Point<gpui::Pixels>>,
    /// 詳細を出している project（O21・右クリックの「詳細…」）。
    task_details: Option<usize>,
    /// 接続先の登録のダイアログ（O37・G01）。
    ssh_registering: Option<ssh_register::SshRegistering>,
    /// 自動で名付けたブランチの改名の予約（O23・A23・Task の SpaceId ごと・この起動の間だけ）。
    auto_branches: HashMap<SpaceId, task_creation::AutoBranch>,
    /// 系譜グラフの表示（扇形/リバー/ツリー/カード・M14 #4）。
    graph_view: GraphView,
    /// 編隊セルの ⋯ メニュー（片付けの 4 段を 1 枚に並べる・2026-07-27）。
    fleet_cell_menu: Option<FleetCellMenuState>,
    /// 編隊下段のタブ（ニュース / ターミナル・2026-07-27）。
    fleet_bottom_view: FleetBottomView,
    /// solo で AI パネルだけを全画面にしているか（2026-07-27）。レールは残す（プロジェクト切替と
    /// 復帰の導線を失わないため）。エディタ列・エクスプローラ・下ドックは畳む。
    agent_full_screen: bool,
    /// AgentPanel のボタンから届いた全画面切替要求。child event の購読には `Window` が無いため、
    /// 次の effect cycle で Window を持つ共通処理へ渡す。偶数回の要求は相殺する。
    pending_agent_full_screen_toggle: bool,
    /// 下段の高さ（px）。上縁ドラッグで変わる。ニュース/ターミナルで共有する（同じ 1 枚だから）。
    bottom_height: f32,
    resizing_bottom: bool,
    /// 右に置いたターミナルの幅（px・`terminal_position: "right"`）。左縁ドラッグで変わる。
    side_terminal_width: f32,
    resizing_side_terminal: bool,
    /// Task カードのサイドペインが占める割合（会話との境をドラッグ・全カード共通）。
    side_pane_ratio: f32,
    /// サイドペインの境をドラッグ中か。`(開始時の割合, カード幅 px)`。
    resizing_side: Option<(f32, f32)>,
    resize_start_y: f32,
    resize_start_height: f32,
    /// 相対時刻（開始/最終入力の「N分前」）を編隊・herd 表示中だけ更新する 30 秒時計が稼働中か
    /// （多重起動防止。両方閉じたら次 tick で自停止＝idle 予算を守る・M14）。
    fleet_clock: bool,
    settings_view: Entity<settings::SettingsView>,
    pending_settings_command: Option<(String, String)>,
    /// 設定画面の「settings.json を開く」。subscription は Window を持たないため effect cycle 末尾で処理。
    pending_open_settings_json: bool,
    /// `ne` CLI から IPC（control_ipc の `open`）で届いたパス。ハンドラは Window を持たないため
    /// effect cycle 末尾で `open_external_paths`（Finder 由来と同じ入口）に流す。
    pending_external_open: Vec<PathBuf>,
    /// `ne <path>:<line>[:<column>]` の行へのジャンプ（0 始まりの行・列）。`pending_external_open` で
    /// ファイルを開いた後に、同じ effect cycle で位置を見せる。
    pending_external_goto: Vec<(PathBuf, usize, usize)>,
    /// SSH askpass の要求（原文プロンプト・応答の戻り口）。IPC スレッドは Window を持てないので
    /// ここに積み、effect cycle の末尾（`process_pending_shell_effects`）で入力欄を開く。
    pending_askpass: Option<(String, u32, std::sync::mpsc::Sender<serde_json::Value>)>,
    /// askpass 入力欄へフォーカスを移す予約（描画を 1 フレーム挟んでから当てる・`open_askpass`）。
    pending_askpass_focus: bool,
    /// Remote SSH の統合ターミナル内 `ne` から、open 専用 gateway 越しに届いた SSH URI。
    /// 接続を伴うので IPC ハンドラ内では始めず、effect cycle 末尾で remote 接続経路へ流す。
    pending_remote_open: Vec<String>,
    confetti: bool,
    agent_width: f32,
    resizing_agent: bool,
    resize_start_x: f32,
    resize_start_width: f32,
    explorer_width: f32,
    resizing_explorer: bool,
    /// エクスプローラのツリー（仮想化した `uniform_list`）のスクロール。命名の入力行を
    /// 見える位置へ寄せるのに使う（見えない行は描かれない＝入力が見えなくなるため）。
    explorer_scroll: gpui::UniformListScrollHandle,
    /// エクスプローラのフォーカス（`explorer_view.rs` の root div が `track_focus` で載せる）。
    /// ここにある間だけ ⌘Z がファイル操作の取り消しになる（keymap の `Explorer` コンテキスト・H30）。
    /// エディタにフォーカスがある時の ⌘Z は従来どおりエディタの undo。
    explorer_focus: FocusHandle,
    /// エクスプローラで押して開いたばかりのファイル。フォーカスはエディタへ移るので、この間の ⌥⌘C は
    /// `path:行` ではなく Finder と同じくそのファイルのパスをコピーする。ほかの所を押す・エディタに
    /// 打つと外れる（2026-09-30）。
    explorer_clicked_file: Option<PathBuf>,
    should_move_window: bool,
    /// レール項目のドラッグ状態（index・押下位置・閾値超えフラグ）。窓の外で離すと
    /// 擬似 tear-off = その位置に新窓（M13。本物の tear-off は gpui 未対応・DECISIONS）。
    rail_drag: Option<(usize, Point<gpui::Pixels>, bool)>,
    /// レールのフォーカス（`rail_view.rs` の root div が `track_focus` で載せる）。
    /// ここにフォーカスがある間だけ**素の ↑/↓ がプロジェクト切替**になる（2026-09-12 本人要望・
    /// 「レールを突いて上下だけで動きたい」）。以前は `rail_active` フラグでタブ切替（⌘{ ⌘}）を
    /// プロジェクト切替に化けさせていたが、キーの意味が press 履歴で変わる隠れモードなので廃止した。
    ///
    /// キーマップに素の ↑/↓ を足す道は使えない: gpui はコンテキスト無しのバインドを**最深**として
    /// 解決するので（`Keymap::binding_enabled`）、エディタのキャレット移動を全域で殺す。逆に
    /// Workspace コンテキストへ足すと Editor コンテキストより浅く負ける。**本物のフォーカスを
    /// レールへ渡してエディタを dispatch 経路から外す**のが唯一の筋（`on_rail_key_down`）。
    rail_focus: FocusHandle,
    /// スレッド一覧のキーの宛先（↑↓ でスレッドを切り替える）。
    threads_focus: FocusHandle,
    /// スレッド一覧の枠の list（見えている枠だけ描く）。
    herd_list: gpui::ListState,
    /// list に伝え済みの枠の並び。描画中に比べて、変わった枠だけ測り直す。
    herd_list_shape: std::cell::RefCell<Vec<herd_view::HerdGroupShape>>,
    /// 選んでいる行の位置（見えていなければスクロールする）。
    herd_current_row_bounds: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
}

struct WorkspaceOverlays {
    picker: Option<Entity<Picker>>,
    picker_mode: PickerMode,
    picker_files: Vec<PathBuf>,
    picker_themes: Vec<(SharedString, ThemeSource)>,
    /// 書体のピッカーの行（入っている書体）と、選んだ書体を書く設定のキー（O27）。
    picker_fonts: Vec<String>,
    picker_font_key: &'static str,
    /// シェルのピッカーの行（入っているシェル・O25）。
    picker_shells: Vec<terminal_settings::ShellChoice>,
    /// 「シェルを選んで新しく開く」で開く先のドック（設定のシェルを選ぶ時は `None`）。
    picker_shell_dock: Option<gpui::WeakEntity<terminal_view::TerminalDock>>,
    /// パレットの「新しいスレッド（…）」のうち設定で足したエージェントの行（表示名・H1）。行の id は
    /// [`overlays::PALETTE_CUSTOM_AGENT_ROW`] からの通し番号（コマンドの登録簿の番号と重ならない）。
    picker_agent_threads: Vec<SharedString>,
    theme_before_preview: Option<Theme>,
    /// Picker の入力欄（IME の正しい `EditorView::plain`）。中身を Picker のクエリへ写す。
    picker_input: Option<Entity<EditorView>>,
    /// Picker の通知と入力欄の購読（閉じると一緒に落ちる）。
    picker_subscriptions: Vec<Subscription>,
    color_picker: Option<ColorPickerState>,
    rail_menu: Option<RailMenuState>,
    /// エディタタブの右クリックメニュー。
    tab_menu: Option<TabMenuState>,
    /// worktree 削除の確認ダイアログ（2026-07-27）。何を失うかを git に聞いて見せる。
    worktree_delete: Option<worktree_delete::WorktreeDeleteConfirm>,
    /// ⌘Q・最後の窓を閉じる時の確認（O4）。動いているものがある時だけ開く。
    quit_confirm: Option<quit_guard::QuitConfirmState>,
    ssh_input: Option<(String, FocusHandle)>,
    /// SSH の askpass 入力欄（パスワード / passphrase / host key 確認）。`ssh` が TTY を
    /// 持たない GUI 起動でも訊けるようにするための口（`remote_ssh.rs`）。
    askpass: Option<remote_ssh::AskpassPrompt>,
    ssh_connecting: bool,
    add_project_dialog_open: bool,
    pending_project_switch: Option<usize>,
    /// キーボードショートカット一覧オーバーレイ。`Some(focus)`＝開いている（Escape 受けに focus を持つ）。
    shortcut_sheet: Option<FocusHandle>,
    /// キー割り当ての画面の編集の状態（ショートカット一覧を開いている間・O27）。
    keymap_editing: Option<keymap_editing::KeymapEditing>,
    /// About モーダル（メニュー「necoder について」/「アップデートを確認…」）。同じく focus = Escape 受け。
    about: Option<FocusHandle>,
    /// 使用量のポップオーバー（statusbar のチップから・O11）。
    usage_popover: Option<usage_view::UsagePopoverState>,
    /// Ports（O5・開いている間だけ Some）。
    ports: Option<ports::PortsState>,
    /// 通知の履歴の一覧（titlebar のベル・O13・開いている間だけ Some）。
    inbox: Option<inbox::InboxPopoverState>,
    /// リソース（メモリとプロセス・O22・開いている間だけ Some）。
    resources: Option<resources::ResourcesState>,
    /// 片付け（Task をまとめて終了 / worktree を削除・O22・開いている間だけ Some）。
    cleanup: Option<cleanup::CleanupState>,
    /// 使用量の統計の画面（パレット「使用量: 統計を開く」・O11）。
    usage_stats: Option<usage_view::UsageStatsState>,
    /// スレッド履歴（⌘⇧H・O15）。このプロジェクトのスレッド・エージェントの過去の会話・全文検索。
    thread_history: Option<history_view::ThreadHistoryState>,
    /// キーボードでのプロジェクト切替（⌃⌘↑↓ / ⌘1..9）の瞬間だけ、中央に行き先の名前を
    /// 大きくフラッシュ表示する（色でも判るが名前で確定させる・2026-09-01 本人要望）。
    project_flash: Option<ProjectFlash>,
    /// フラッシュの世代番号。連打時に古い自動消灯タイマーが新しい表示を消さないための照合。
    project_flash_gen: u32,
}

/// プロジェクト切替フラッシュの表示内容（切替時に確定してキャッシュ・render は読むだけ）。
struct ProjectFlash {
    name: SharedString,
    /// ⎇ ブランチ（宛先チップと同じ`branch` → `worktree_branch` の順で解決）。
    branch: Option<SharedString>,
    color: Hsla,
    generation: u32,
}

struct NotificationCenter {
    /// 右下のトースト（新しいものが末尾・最大 4 枚）。押した時の行き先は `ToastAction`。
    toasts: Vec<notifications::Toast>,
    toast_gen: u32,
    /// 前回クラッシュのログパス（起動時に pending マーカーから 1 回だけ拾う・M13）。
    /// Some の間 statusbar に ⚠ チップ → クリックでバグ報告 Issue を開いて消える。
    crash_notice: Option<PathBuf>,
    /// ニュースフィード（管制 P2）: `task_events` と同型の時系列ログ（新しいものが先頭）。
    /// 起動時に DB から backfill し、以後は task_events へ書くのと同じ場所で live に積む。
    /// **Captain の采配も同じ形でここへ載る**（監査可能なニュース・FLEET-V2 §5.6）。
    news: Vec<NewsItem>,
    /// 通知の履歴（ベル・O13）。古いものが先頭・最新 `inbox::INBOX_LIMIT` 件。
    inbox: Vec<inbox::InboxItem>,
}

/// ニュース 1 行（mock `fleet-dashboard.html` 下段の書式）: 時刻 + 帰属チップ + **太字名** + イベント文。
#[derive(Clone)]
pub(crate) struct NewsItem {
    pub at_ms: i64,
    /// 帰属チップの色（スレッド色 / TaskSpace 色）。**色は識別・種別は形**（Captain は丸チップ）。
    pub color: Hsla,
    /// 太字部（タスク名 / スレッド名 / 「Captain」）。
    pub title: SharedString,
    pub text: SharedString,
    pub kind: NewsKind,
    /// どの Task の出来事か（押すとその Task へ・O13）。Captain の采配は None（押すと Captain へ）。
    pub space: Option<SpaceId>,
}

/// ニュースのイベント種別（task_events の kind と同じ語彙・Captain の采配も同じログに載る）。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum NewsKind {
    PhaseChange,
    Permission,
    Digest,
    Integration,
    /// Captain の采配（丸チップ・FLEET-V2 §5.6）。
    Captain,
    HumanSend,
}

struct WorkspacePersistence {
    /// 窓セッションの書き手。None = この窓は永続化しない（offscreen 撮影・テスト）。
    session_writer: Option<WindowSessionWriter>,
    storage: Option<storage::Storage>,
}

struct UpdateController {
    status: Option<(updater::UpdateInfo, UpdateState)>,
    /// 手動確認（メニュー / About モーダル）の進み。自動チェックの `status` と独立
    /// — 新版が見つかったら `status` に合流し、こちらは Idle に戻る。
    manual: ManualUpdateCheck,
}

/// 手動の更新確認の段階（About モーダルの表示を兼ねる）。
#[derive(Clone, PartialEq, Eq)]
enum ManualUpdateCheck {
    /// 何もしていない（ボタンだけ出す）。
    Idle,
    /// 確認中（多重 spawn は `start_manual_update_check` の入口ガードで防ぐ）。
    Checking,
    /// 確認済み・最新だった。
    UpToDate,
    /// 確認そのものに失敗（ネット断等）。
    Failed(SharedString),
}

pub struct Workspace {
    project_sessions: ProjectSessions,
    /// 画面に当てているテーマ（`theme_base` に settings の `theme_overrides` を当てたもの）。
    theme: Theme,
    /// 上書きを当てる前のテーマ。色の上書きだけが変わった時は、これに当て直す（テーマを読み直さない）。
    theme_base: Theme,
    focus_handle: FocusHandle,
    chrome: ChromeState,
    overlays: WorkspaceOverlays,
    notifications: NotificationCenter,
    persistence: WorkspacePersistence,
    updater: UpdateController,
    /// この窓がアクティブ（OS のキー窓）か。render と窓のアクティブ化の通知で更新する。管制の
    /// マスコット等が「動き」を止める判定と、OS の通知を出すかの判定（O12）に使う。
    window_active: bool,
    /// 経過秒・承認待ち表示だけの1Hz時計。マスコットの5/10fps時計は子Entityに分離済み。
    visual_tick: u64,
    visual_ticker: bool,
    /// remote host ごとの接続状態の購読（host id → pump）。statusbar の SSH チップが
    /// 「接続中/切断」を即時に映すための配線（`remote_connection.rs`・2026-09-08）。
    connection_pumps: std::collections::HashMap<String, remote_connection::ConnectionPump>,
    /// 編隊レベルの ✳ 総括（Tier 2・P4）。キューに影響する遷移から 5s デバウンスで oneshot 生成。
    /// **状態を上書きしない**（数字とキューは事実層・これは Captain バーに添える文）。
    control_summary: Option<SharedString>,
    /// 総括のデバウンス世代（最新の遷移だけが生成を走らせる）。
    control_summary_gen: u32,
    /// `on_focus_lost` は Window が得られる初回 render で一度だけ登録する。
    focus_recovery_installed: bool,
    /// 直近の render 時点で GPUI がフォーカスしていた要素。ネイティブ WebView から OS の
    /// キーボードフォーカスを取り返す合図（フォーカスが動いた＝キー操作で別の面へ移った）に使う。
    last_focused: Option<FocusHandle>,
    /// `projects[i]` が構築時の `sources` の何番目から来たか。開けなかった source は飛ばされるので、
    /// タブ列の復元（`restore_open_file`）はこの写像を通す。1 回使ったら空にする。
    restored_source_map: Vec<usize>,
    /// この窓のハンドル（render で控える）。Window を持たない場面（パネルのイベント）で
    /// 「いまこの窓を見ているか」を OS 通知の判断に使う（O12）。
    window_handle: Option<gpui::AnyWindowHandle>,
    /// 手を止めた時の自動保存の予約の世代（最後の編集の予約だけが保存する・O26）。
    auto_save_generation: u64,
}

/// プロジェクト色ピッカーの状態（識別用の厳選スウォッチ + 任意 hex 入力）。
/// hex 入力は rename と同じ流儀（keystroke を直接 String に積む）。
struct ColorPickerState {
    /// 対象プロジェクトのレール index。
    project_index: usize,
    /// ポップオーバー表示位置（右クリック位置 or アクティブ項目のアンカー）。
    position: Point<gpui::Pixels>,
    /// 任意 hex 入力の編集中文字列（`#` 抜き・0-9a-fA-F 最大 6 桁）。
    hex: String,
    /// キーストローク取り込み用フォーカス。
    focus: FocusHandle,
}

impl Deref for Workspace {
    type Target = ProjectSession;

    fn deref(&self) -> &Self::Target {
        &self.project_sessions
    }
}

impl DerefMut for Workspace {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.project_sessions
    }
}

fn breadcrumb_text(root: Option<&Path>, path: Option<&Path>) -> String {
    let Some(path) = path else {
        return String::new();
    };
    let relative = match root.and_then(|root| path.strip_prefix(root).ok()) {
        Some(relative) => relative,
        None => {
            return path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default();
        }
    };
    relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy().to_string())
        .collect::<Vec<_>>()
        .join(" › ")
}

/// Task 名がプレースホルダ（"Task" / "Task <数字>"）のままか。AI 命名の引き継ぎ判定（2026-07-24）。
pub(crate) fn is_placeholder_task_title(title: &str) -> bool {
    title == "Task"
        || title
            .strip_prefix("Task ")
            .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()))
}

/// パスの末尾 `max` 階層のフォルダ名（ルート `/` は除く）。エクスプローラの上位階層ブレッドクラム用。
/// titlebar beacon のドット。状態の反復アニメーションはマスコットへ一本化し、ここは静止表示。
fn beacon_dot(_id: impl Into<gpui::ElementId>, color: Hsla, running: bool) -> gpui::AnyElement {
    let base = if running { color } else { color.alpha(0.5) };
    div()
        .size(px(8.))
        .rounded(px(4.))
        .flex_none()
        .bg(base)
        .into_any_element()
}

/// スレッド状態 → 表示ラベル（beacon / フッターロールアップ / ⌘O / herd で共用・i18n）。
pub(crate) fn activity_label(activity: agent_panel::ThreadActivity) -> SharedString {
    use agent_panel::ThreadActivity;
    match activity {
        ThreadActivity::Working => i18n::t!("agent.state_working").into(),
        ThreadActivity::Blocked => i18n::t!("agent.state_blocked").into(),
        ThreadActivity::Done { interrupted: false } => i18n::t!("agent.state_done").into(),
        ThreadActivity::Done { interrupted: true } => {
            i18n::t!("agent.state_done_interrupted").into()
        }
        ThreadActivity::Idle => i18n::t!("agent.state_idle").into(),
    }
}

/// 「開始 N分前 · 入力 N分前」の 1 行（herd 行 / 編隊セル状態行で共用・M14）。
/// いつスタートして最終いつ入力したかをサクッと見せる。入力がまだ無ければ「開始 …」だけ。
pub(crate) fn thread_times_label(
    created_at_ms: i64,
    last_input_at_ms: Option<i64>,
) -> SharedString {
    let started =
        i18n::t!("time.started", "when" => agent_panel::relative_time_label(created_at_ms));
    match last_input_at_ms {
        Some(last_input_at_ms) => SharedString::from(format!(
            "{started} · {}",
            i18n::t!("time.last_input", "when" => agent_panel::relative_time_label(last_input_at_ms))
        )),
        None => SharedString::from(started),
    }
}

/// 拡張子別のアイコン色（識別用。theme の syntax パレットを流用＝色による方向感覚）。
fn file_type_color(name: &str, theme: &Theme) -> Hsla {
    let extension = name.rsplit('.').next().unwrap_or("").to_lowercase();
    let syntax = &theme.syntax;
    match lang::language_for_name(name) {
        Some(lang::LanguageId::Rust) => syntax.number,
        Some(lang::LanguageId::Toml | lang::LanguageId::Yaml | lang::LanguageId::Json) => {
            syntax.function
        }
        Some(lang::LanguageId::Markdown) => theme.fg2,
        Some(
            lang::LanguageId::TypeScript | lang::LanguageId::Tsx | lang::LanguageId::JavaScript,
        ) => syntax.type_,
        Some(lang::LanguageId::Python | lang::LanguageId::Go | lang::LanguageId::Bash) => {
            syntax.string
        }
        Some(lang::LanguageId::Html | lang::LanguageId::Css) => syntax.keyword,
        Some(lang::LanguageId::C | lang::LanguageId::Cpp) => syntax.type_,
        // O30 で足したハイライト言語は、専用アイコンを用意するまで従来どおり既定色。
        Some(
            lang::LanguageId::Java
            | lang::LanguageId::Ruby
            | lang::LanguageId::Php
            | lang::LanguageId::Sql
            | lang::LanguageId::Dockerfile
            | lang::LanguageId::Lua
            | lang::LanguageId::Elixir
            | lang::LanguageId::Zig
            | lang::LanguageId::Make
            | lang::LanguageId::CMake
            | lang::LanguageId::Protobuf
            | lang::LanguageId::GraphQl,
        ) => theme.fg1,
        None if matches!(
            extension.as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "ico"
        ) =>
        {
            syntax.macro_
        }
        None if matches!(extension.as_str(), "txt" | "log") => theme.fg2,
        None => theme.fg1,
    }
}

/// ファイル名（とディレクトリか否か）から SVG アイコンのパスを引く。言語ロゴ = Simple Icons（CC0）、
/// フォルダ/汎用 = Lucide（ISC）。拡張子判定は `lang` の言語表に寄せ、名前でしか判らないもの
/// （Dockerfile・.git*）だけ先に拾う。未知の拡張子は汎用ファイルにフォールバック。
fn file_icon_path(name: &str, is_dir: bool, is_expanded: bool) -> &'static str {
    if is_dir {
        return if is_expanded {
            "icons/folder-open.svg"
        } else {
            "icons/folder.svg"
        };
    }
    let lower = name.to_ascii_lowercase();
    if lower == "dockerfile" || lower.starts_with("dockerfile.") || lower.ends_with(".dockerfile") {
        return "icons/file-docker.svg";
    }
    if lower.starts_with(".git") {
        // .gitignore / .gitattributes / .gitmodules など（拡張子を持たない git 系）。
        return "icons/file-git.svg";
    }
    let extension = lower.rsplit('.').next().unwrap_or("");
    match lang::language_for_name(name) {
        Some(lang::LanguageId::Rust) => "icons/file-rust.svg",
        Some(lang::LanguageId::JavaScript) => "icons/file-javascript.svg",
        Some(lang::LanguageId::TypeScript) => "icons/file-typescript.svg",
        Some(lang::LanguageId::Tsx) => "icons/file-tsx.svg",
        Some(lang::LanguageId::Python) => "icons/file-python.svg",
        Some(lang::LanguageId::Go) => "icons/file-go.svg",
        Some(lang::LanguageId::Json) => "icons/file-json.svg",
        Some(lang::LanguageId::Yaml) => "icons/file-yaml.svg",
        Some(lang::LanguageId::Toml) => "icons/file-toml.svg",
        Some(lang::LanguageId::Html) => "icons/file-html.svg",
        Some(lang::LanguageId::Css) => "icons/file-css.svg",
        Some(lang::LanguageId::Markdown) => "icons/file-markdown.svg",
        Some(lang::LanguageId::Bash) => "icons/file-shell.svg",
        Some(lang::LanguageId::C) => "icons/file-c.svg",
        Some(lang::LanguageId::Cpp) => "icons/file-cpp.svg",
        Some(lang::LanguageId::Dockerfile) => "icons/file-docker.svg",
        // O30 で足したハイライト言語は、専用アイコンを用意するまで従来どおり汎用ファイル。
        Some(
            lang::LanguageId::Java
            | lang::LanguageId::Ruby
            | lang::LanguageId::Php
            | lang::LanguageId::Sql
            | lang::LanguageId::Lua
            | lang::LanguageId::Elixir
            | lang::LanguageId::Zig
            | lang::LanguageId::Make
            | lang::LanguageId::CMake
            | lang::LanguageId::Protobuf
            | lang::LanguageId::GraphQl,
        ) => "icons/file-generic.svg",
        None if matches!(
            extension,
            "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "ico" | "bmp" | "avif"
        ) =>
        {
            "icons/file-image.svg"
        }
        None if matches!(extension, "txt" | "log" | "text") => "icons/file-text.svg",
        None => "icons/file-generic.svg",
    }
}

/// エクスプローラのファイル/フォルダアイコン（SVG・単色マスク）。形で型を見分け、色は
/// `file_type_color` で薄く付ける（フォルダは folder 色）。固定幅スロットに入れて名前を揃える。
fn file_icon(name: &str, is_dir: bool, is_expanded: bool, theme: &Theme) -> impl IntoElement {
    let color = if is_dir {
        theme.folder_icon()
    } else {
        file_type_color(name, theme)
    };
    div()
        .flex_none()
        .w(px(16.))
        .flex()
        .items_center()
        .justify_center()
        .child(
            svg()
                .path(file_icon_path(name, is_dir, is_expanded))
                .size(px(14.))
                .text_color(color),
        )
}

/// アイコングリッド用の大きめアイコン（[`file_icon`] の約 2 倍）。
fn icon_large(name: &str, is_dir: bool, theme: &Theme) -> impl IntoElement {
    let color = if is_dir {
        theme.folder_icon()
    } else {
        file_type_color(name, theme)
    };
    div().flex().items_center().justify_center().child(
        svg()
            .path(file_icon_path(name, is_dir, false))
            .size(px(30.))
            .text_color(color),
    )
}

impl Focusable for Workspace {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.active_editor() {
            Some(editor) => editor.read(cx).focus_handle(cx),
            None => self.focus_handle.clone(),
        }
    }
}

impl Workspace {
    /// 管制マスコットの 10fps と、承認待ちの低頻度 pulse（単独時2fps）を束ねる時計。
    /// 対象が見えない時や窓の非アクティブ化で次の tick に自停止する。
    fn ensure_visual_ticker(&mut self, cx: &mut Context<Self>) {
        if self.visual_ticker {
            return;
        }
        self.visual_ticker = true;
        cx.spawn(async move |workspace, cx| loop {
            let next_delay = workspace.update(cx, |workspace, cx| {
                let attention_visible = workspace.waiting_thread.is_some();
                if !workspace.window_active || !attention_visible {
                    workspace.visual_ticker = false;
                    return None;
                }
                workspace.visual_tick = workspace.visual_tick.wrapping_add(1);
                cx.notify();
                Some(std::time::Duration::from_secs(1))
            });
            let Ok(Some(delay)) = next_delay else {
                break;
            };
            cx.background_executor().timer(delay).await;
        })
        .detach();
    }

    /// Window を必要とする child event の後処理が残っているか。
    ///
    /// child の subscription は `Window` を受け取らないため、描画中に実行せず、現在の
    /// effect cycle の末尾へまとめて送る。これにより root Render は状態変更や I/O を行わない。
    fn has_pending_shell_effects(&self) -> bool {
        self.chrome.pending_agent_full_screen_toggle
            || self.chrome.pending_chat_peek_handoff.is_some()
            || self.chrome.pending_settings_command.is_some()
            || self.chrome.pending_open_settings_json
            || !self.chrome.pending_external_open.is_empty()
            || !self.chrome.pending_external_goto.is_empty()
            || self.chrome.pending_askpass.is_some()
            || self.chrome.pending_askpass_focus
            || !self.chrome.pending_remote_open.is_empty()
            || self.pending_transient_tab.is_some()
            || self.pending_open_history
            || self.overlays.pending_project_switch.is_some()
            || self.pending_navigation.is_some()
            || self.pending_preview.is_some()
            || self.pending_web_url.is_some()
            || self.chrome.pending_chat_mode
            || self.pending_close_clean_tabs
            || self.pending_open_git_diff.is_some()
            || self.pending_stage_hunk.is_some()
            || self.chrome.focus_next_frame.is_some()
            || self.conflict_view_is_stale()
            || self.chrome.pending_font_picker.is_some()
            || self.chrome.pending_shell_picker
            || self.chrome.pending_first_thread
            || self.chrome.pending_terminal_shell_menu.is_some()
    }

    fn process_pending_shell_effects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 先頭で: Editor へ移った後の session に、同じ effect cycle の pending_navigation 等が効く。
        if let Some(panel) = self.chrome.pending_chat_peek_handoff.take() {
            self.hand_chat_peek_to_editor(panel, window, cx);
        }
        // 窓を持たない経路（パネルのイベント）で開いた入力欄・閉じた後の戻り先へフォーカスを渡す。
        if let Some(focus) = self.chrome.focus_next_frame.take() {
            window.focus(&focus, cx);
        }
        // 衝突を並べて見る 1 枚: 開いた時のタブがもう前に無い・見せる衝突が無いなら閉じる（O19）。
        if self.conflict_view_is_stale() {
            self.close_conflict_view(window, cx);
        }
        if let Some(key) = self.chrome.pending_font_picker.take() {
            self.open_font_picker(key, window, cx);
        }
        if self.chrome.pending_shell_picker {
            self.chrome.pending_shell_picker = false;
            self.open_shell_picker(window, cx);
        }
        if let Some(dock) = self.chrome.pending_terminal_shell_menu.take() {
            self.open_new_terminal_shell_picker(dock, window, cx);
        }
        if self.chrome.pending_agent_full_screen_toggle {
            self.chrome.pending_agent_full_screen_toggle = false;
            self.toggle_agent_full_screen_state(window, cx);
        }
        if let Some((command, title)) = self.chrome.pending_settings_command.take() {
            self.open_command_terminal(&command, &title, window, cx);
        }
        if self.chrome.pending_open_settings_json {
            self.chrome.pending_open_settings_json = false;
            self.open_user_settings_json(window, cx);
        }
        if !self.chrome.pending_external_open.is_empty() {
            let paths = std::mem::take(&mut self.chrome.pending_external_open);
            self.open_external_paths(paths, window, cx);
        }
        // 開いた直後のファイルへ（既に開いていればタブを前に出して）その行を見せる。
        for (path, row, column) in std::mem::take(&mut self.chrome.pending_external_goto) {
            self.open_file_then(path, window, cx, move |editor, cx| {
                editor.reveal_position(row, column, cx);
            });
        }
        // 入力欄は前フレームで描画済み = dispatch tree に居るので、ここで初めて focus が定着する。
        if self.chrome.pending_askpass_focus {
            self.chrome.pending_askpass_focus = false;
            if let Some(prompt) = self.overlays.askpass.as_ref() {
                let focus = prompt.focus.clone();
                window.focus(&focus, cx);
                self.ensure_askpass_caret_blink(cx);
            }
        }
        if let Some((prompt, attempt, respond)) = self.chrome.pending_askpass.take() {
            self.open_askpass(prompt, attempt, respond, cx);
        }
        if !self.chrome.pending_remote_open.is_empty() {
            let uris = std::mem::take(&mut self.chrome.pending_remote_open);
            for uri in uris {
                self.connect_ssh_and_open(uri, cx);
            }
        }
        if let Some((title, buffer)) = self.pending_transient_tab.take() {
            self.open_transient_tab(title, buffer, window, cx);
        }
        if self.pending_open_history {
            self.pending_open_history = false;
            self.open_thread_history(&ThreadHistory, window, cx);
        }
        if let Some(index) = self.overlays.pending_project_switch.take() {
            self.switch_project(index, window, cx);
        }
        // 切り替えの後に置く（③で選んだフォルダのパネルにスレッドを用意する）。
        if std::mem::take(&mut self.chrome.pending_first_thread) {
            self.open_first_thread(window, cx);
        }
        if let Some((path, line, column)) = self.pending_navigation.take() {
            self.record_nav_position(cx);
            self.open_file_then(path, window, cx, move |editor, cx| {
                editor.reveal_position(line, column, cx);
            });
        }
        if std::mem::take(&mut self.chrome.pending_chat_mode) {
            self.set_chat_mode(true, window, cx);
        }
        if std::mem::take(&mut self.pending_close_clean_tabs) {
            // Chat: 見ているチャットが替わった。前のチャットの成果物を閉じる（未保存の編集と
            // ピン留めは残す）。
            for index in (0..self.tabs.len()).rev() {
                if !self.tabs[index].is_dirty(cx) && !self.tabs[index].pinned {
                    self.close_tab_at(index, window, cx);
                }
            }
        }
        if let Some(path) = self.pending_preview.take() {
            let keeps_focus = std::mem::take(&mut self.pending_preview_keeps_focus);
            self.record_nav_position(cx);
            let kind = chat_core::folder::preview_kind(&path);
            self.open_file_then(path, window, cx, move |editor, cx| match kind {
                Some(chat_core::folder::PreviewKind::Markdown) => {
                    editor.set_rendered_markdown(true, cx)
                }
                _ => editor.set_rendered_html(true, cx),
            });
            // エージェントが書いた成果物を出す時は、書きかけの入力からフォーカスを奪わない。
            if keeps_focus && self.chat_mode() {
                let panel = self.agent_panel.clone();
                self.agent_active = true;
                window.defer(cx, move |window, cx| {
                    panel.update(cx, |panel, cx| panel.focus_composer(window, cx));
                });
            }
        }
        if let Some(path) = self.pending_open_git_diff.take() {
            self.open_diff_tab_for(path, None, project::DiffBase::Head, window, cx);
        }
        if let Some(url) = self.pending_web_url.take() {
            self.open_web_tab(url, window, cx);
        }
        if let Some(hunk) = self.pending_stage_hunk.take() {
            self.stage_hunk(hunk, cx);
        }
    }

    /// ネイティブ WebView は GPUI の描画木から外れても OS 子ビューとして残るため、各 render の
    /// レイアウト状態を可視性へ同期する。対象はネイティブ子ビューを載せるタブ（ローカル HTML
    /// プレビュー・PDF タブ・Web タブ）だけで、通常のエディタには触れない。
    fn sync_native_view_visibility(&mut self, window: &Window, cx: &mut Context<Self>) {
        let chat_active = self.project_sessions.chat_active;
        let active_session = self.project_sessions.active;
        // Chat は右のエディタ領域が常に出ている（Fleet / AI 全画面とは排他なので見なくてよい）。
        let editor_area_shown = (chat_active
            || (!self.chrome.fleet_mode && !self.chrome.agent_full_screen))
            && !self.chrome.show_settings;
        let editor_surface_visible = editor_area_shown && !self.overlay_hides_native_view(cx);
        // OS の子ビューは GPUI の描画木から外れても残るので、**見えていない session の分も**
        // 明示的に隠す（Chat ⇄ プロジェクトの切替で、裏の session のプレビューが浮いて残らない）。
        let sessions = self
            .project_sessions
            .sessions
            .iter()
            .enumerate()
            .map(|(index, session)| (!chat_active && index == active_session, session))
            .chain(
                self.project_sessions
                    .chat
                    .iter()
                    .map(|session| (chat_active, session)),
            );
        for (session_shown, session) in sessions {
            for (tab_index, tab) in session.tabs.iter().enumerate() {
                let visible =
                    editor_surface_visible && session_shown && tab_index == session.active_tab;
                if let Some(pdf) = tab.pdf().cloned() {
                    pdf.update(cx, |pdf, cx| pdf.set_surface_active(visible, false, cx));
                    continue;
                }
                if let Some(web) = tab.web().cloned() {
                    // 別のタブ・別のプロジェクト・Fleet / 設定などへ移った Web タブの Web Inspector
                    // （別の窓）は閉じる（取り残さない）。オーバーレイで隠れている間は閉じない —
                    // Inspector は別の窓なので覆わないし、パレットを開いただけで消えると困る。
                    let shown =
                        editor_area_shown && session_shown && tab_index == session.active_tab;
                    web.update(cx, |web, cx| {
                        web.set_surface_active(visible, false, cx);
                        if !shown {
                            web.close_devtools(cx);
                        }
                    });
                    continue;
                }
                if lang::language_for_path(&tab.path) != Some(lang::LanguageId::Html) {
                    continue;
                }
                let Some(editor) = tab.editor().cloned() else {
                    continue;
                };
                editor.update(cx, |editor, cx| {
                    editor.set_surface_active(visible, false, cx)
                });
            }
        }
        // GPUI のフォーカスが動いた ＝ キー操作で別の面（composer・検索欄など）へ移った合図。
        // 行き先がプレビュー自身でなければ OS のキーボードフォーカスを GPUI へ返す。
        // クリックでの移動は capture フェーズの mouse down（`release_native_key_focus`）が先に返す。
        let focused = window.focused(cx);
        if self.last_focused != focused {
            self.last_focused = focused.clone();
            let native_focus = self.active_native_view_focus(cx);
            if focused != native_focus {
                self.release_native_key_focus(cx);
            }
        }
    }

    /// GPUI のオーバーレイが開いている＝ネイティブ子ビュー（HTML プレビュー / PDF）を隠す合図か。
    ///
    /// OS 子ビュー（WKWebView / WebView2）は同じ窓の GPUI 描画より**常に手前**で、間に層を挟む
    /// 手段が無い。そのため ⌘P・⌘F・メニュー・モーダルを開いてもプレビューが上に残って
    /// 読めない／押せない（2026-09-13 本人報告）。層を作れない以上、**重なる間はネイティブ側を
    /// 隠す**しかない。隠す経路（`set_active(false)`）は OS のキーボードフォーカスも GPUI へ
    /// 返すので、オーバーレイの入力欄に日本語が入らない事故も同時に消える。
    ///
    /// 数えるのは**操作を受けるオーバーレイ**だけ。トースト・プロジェクト名フラッシュ・紙吹雪は
    /// 数えない — 通知が出るたびにプレビューが消える方が邪魔で、どれも押さずに消えるため。
    /// （gpui 内製のツールチップも同じ理由で観測できないが、これも待てば消えるもの。）
    fn overlay_hides_native_view(&self, cx: &App) -> bool {
        self.chrome.new_task.is_some()
            || self.overlays.picker.is_some()
            || self.overlays.color_picker.is_some()
            || self.overlays.rail_menu.is_some()
            || self.overlays.worktree_delete.is_some()
            || self.overlays.ssh_input.is_some()
            || self.overlays.askpass.is_some()
            || self.overlays.shortcut_sheet.is_some()
            || self.overlays.about.is_some()
            || self.overlays.usage_popover.is_some()
            || self.overlays.ports.is_some()
            || self.overlays.inbox.is_some()
            || self.overlays.resources.is_some()
            || self.overlays.cleanup.is_some()
            || self.overlays.usage_stats.is_some()
            || self.overlays.thread_history.is_some()
            || self.search_panel.is_some()
            || self.buffer_search.is_some()
            || self.completion.is_some()
            || self.hover.is_some()
            || self.goto_line.is_some()
            || self.rename_input.is_some()
            || self.inline_edit.is_some()
            || self.code_actions.is_some()
            || self.hunk_menu.is_some()
            || self.git_panel.read(cx).branch_menu.is_some()
            || self.overlays.tab_menu.is_some()
            || self.chrome.chat_menu.is_some()
            || self.chrome.chat_delete_confirm.is_some()
            || self.explorer_context_menu(cx).is_some()
    }

    /// アクティブタブが HTML プレビューならそのエディタ。ネイティブ WebView が OS のキーボード
    /// フォーカスを握りうるのはこの 1 枚だけ（他は非表示になる時点で親へ返している）。
    fn active_html_preview(&self, cx: &App) -> Option<Entity<EditorView>> {
        let editor = self.tabs.get(self.active_tab)?.editor()?;
        editor.read(cx).rendered_html().then(|| editor.clone())
    }

    /// アクティブタブが PDF タブ（ネイティブビューア付き）ならその view。
    fn active_pdf_view(&self, cx: &App) -> Option<Entity<PdfView>> {
        let view = self.tabs.get(self.active_tab)?.pdf()?;
        view.read(cx).has_native_viewer().then(|| view.clone())
    }

    /// アクティブタブが Web タブ（ネイティブの WebView 付き）ならその view。
    pub(crate) fn active_web_view(&self, cx: &App) -> Option<Entity<WebPreviewView>> {
        let view = self.tabs.get(self.active_tab)?.web()?;
        view.read(cx).has_native_viewer().then(|| view.clone())
    }

    /// 今 OS のキーボードフォーカスを握りうるネイティブ子ビューの GPUI 側 focus handle。
    fn active_native_view_focus(&self, cx: &App) -> Option<FocusHandle> {
        if let Some(editor) = self.active_html_preview(cx) {
            return Some(editor.read(cx).focus_handle(cx));
        }
        if let Some(view) = self.active_web_view(cx) {
            return Some(view.read(cx).focus_handle(cx));
        }
        self.active_pdf_view(cx)
            .map(|view| view.read(cx).focus_handle(cx))
    }

    /// ネイティブ WebView が握っている OS のキーボードフォーカス（macOS の first responder）を
    /// GPUI のウィンドウへ返す。
    ///
    /// GPUI にマウスダウンが届いた＝そのクリックは WebView の**外**に落ちた（WebView 上のクリックは
    /// OS 子ビューが食うので GPUI には来ない）。これは「以後のキーは GPUI のもの」という確実な合図で、
    /// ここを取りこぼすと first responder が WebView に残り、IME（日本語）の変換セッションだけが
    /// WebView 側に付いたまま＝ composer に 1 文字も入らないのにショートカットだけ効く状態になる
    /// （生のキーは responder chain を上って GPUI に届くため・2026-09-11）。
    pub(crate) fn release_native_key_focus(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.active_html_preview(cx) {
            editor.update(cx, |editor, cx| {
                editor.set_html_preview_key_focus(false, cx)
            });
        }
        if let Some(view) = self.active_pdf_view(cx) {
            view.update(cx, |view, cx| view.set_key_focus(false, cx));
        }
        if let Some(view) = self.active_web_view(cx) {
            view.update(cx, |view, cx| view.set_key_focus(false, cx));
        }
    }

    /// 窓がアクティブ（OS のキー窓）かを写す。窓のアクティブ化の通知と render の両方から呼ぶ。
    /// GPUI は通知を先に呼んでから描き直すので、前に出た瞬間の処理はここで 1 回だけ行う
    /// （render の側だけで立ち上がりを見ると、通知が先に写した値と比べて取り逃す）。
    fn set_window_active(&mut self, active: bool) {
        let was_active = self.window_active;
        self.window_active = active;
        if active && !was_active {
            // 窓が前に出た = 外で worktree を作った / 消した後かもしれない（O21・ポーリングの代わり）。
            self.forget_fleet_worktrees();
        }
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.chrome.stage_width = f32::from(window.viewport_size().width)
            - 70.
            - if self.chrome.show_left {
                self.chrome.explorer_width
            } else {
                0.
            };
        if !self.focus_recovery_installed {
            self.focus_recovery_installed = true;
            // 窓を離れた（別の窓・別のアプリ）= 他へ移った時の自動保存（O26）。
            cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.auto_save_window_left(cx);
                }
            })
            .detach();
            cx.on_focus_lost(window, |this, window, cx| {
                if let Some(handle) = window.focus_lost_restore_target(cx) {
                    window.focus(&handle, cx);
                    return;
                }
                // レイアウト切替で focused Entity の置き場所が変わっても、dispatch path を
                // ウィンドウ root に孤立させない。最後に操作していた可視面へ必ず着地させる。
                let agent_visible =
                    this.chrome.agent_full_screen || (this.chrome.show_right && this.agent_active);
                this.focus_session_surface(agent_visible, false, window, cx);
            })
            .detach();
            // OS のキー窓の状態（隠す・他のアプリへ移る・別の窓へ移るで外れる）を render を待たずに写す。
            // 隠している間は描画が止まる（display link が止まる）ので、下の render での更新だけでは
            // 「見ている」が残ってしまい、OS の通知（O12）を出し損ねる（R15）。
            cx.observe_window_activation(window, |this, window, _cx| {
                this.set_window_active(window.is_window_active());
            })
            .detach();
        }
        // 承認待ちの脈動など「動き」を止める判定（上の通知でも写す）。
        self.set_window_active(window.is_window_active());
        if self.chrome.fleet_mode {
            self.ensure_fleet_worktrees(cx);
        }
        self.window_handle = Some(window.window_handle());
        if self.window_active && self.waiting_thread.is_some() {
            self.ensure_visual_ticker(cx);
        }
        if self.window_active && (self.chrome.fleet_mode || self.chrome.show_herd) {
            self.ensure_fleet_clock(cx);
        }
        self.sync_native_view_visibility(window, cx);
        // 作業面の出入りで Agent パネルの chrome を合わせる（面を切り替える入口が複数あるので、
        // 呼び出し側に配らず毎 render で 1 箇所に集める＝上の native view と同じ流儀）。
        self.sync_embedded_panels(cx);

        if self.has_pending_shell_effects() {
            let workspace = cx.entity();
            window.defer(cx, move |window, cx| {
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.process_pending_shell_effects(window, cx);
                });
            });
        }
        let theme = self.theme.clone();
        // Linux の自前の窓の縁（client_decorations.rs）。最大化・タイル中は角丸を外す。
        let client_tiling = client_decorations::client_tiling(window);
        // 窓縁のプロジェクト色枠（方向感覚・Peacock 相当。面は塗らず縁の 2px 線のみ = UI-SPEC §1.3）。
        // リモートでは「今どのマシンか」を窓ごと一目で判る signal になる。
        let root = div()
            .key_context("Workspace")
            .track_focus(&self.focus_handle)
            // GPUI 側で押された＝ネイティブ WebView の外のクリック。OS のキーボードフォーカスを
            // 取り返してから各要素の処理へ渡す（capture フェーズ。HTML タブを押した場合は
            // この後の `select_tab` がプレビューへ渡し直す）。
            .capture_any_mouse_down(cx.listener(|this, _event, _window, cx| {
                this.release_native_key_focus(cx);
                // 押したのがエクスプローラのファイルなら、その click（離した時）が付け直す。
                this.chrome.explorer_clicked_file = None;
            }))
            .on_action(cx.listener(|this, _: &NewTask, window, cx| {
                // ⌘N は面ごとに意味が決まる: Chat = 新しいチャット / Fleet = ＋ Task。
                if this.chat_mode() {
                    this.new_chat(&NewChat, window, cx);
                } else if this.chrome.fleet_mode {
                    this.open_new_task(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &StageOne, _, cx| {
                if this.chrome.fleet_mode {
                    this.chrome.stage_columns = 1;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &StageTwo, _, cx| {
                if this.chrome.fleet_mode {
                    this.chrome.stage_columns = 2;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &StageThree, _, cx| {
                if this.chrome.fleet_mode {
                    this.chrome.stage_columns = 3;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleLineage, window, cx| {
                if this.chrome.fleet_mode {
                    this.toggle_formation(window, cx);
                }
            }))
            .on_action(cx.listener(Self::open_file_finder))
            .on_action(cx.listener(Self::undo_file_operation))
            .on_action(cx.listener(Self::open_project_switcher))
            .on_action(cx.listener(Self::open_project_search))
            .on_action(cx.listener(Self::open_buffer_search))
            .on_action(cx.listener(Self::open_buffer_replace))
            .on_action(cx.listener(Self::open_theme_selector))
            .on_action(cx.listener(Self::open_project_color))
            .on_action(cx.listener(Self::toggle_terminal))
            .on_action(cx.listener(Self::toggle_terminal_position))
            .on_action(cx.listener(Self::new_terminal_tab))
            .on_action(cx.listener(Self::move_terminal_to_editor))
            .on_action(cx.listener(Self::toggle_floating_terminal))
            .on_action(cx.listener(|this, _: &ResolveConflictOurs, _window, cx| {
                this.resolve_conflict(conflicts::ConflictSide::Ours, cx)
            }))
            .on_action(cx.listener(|this, _: &ResolveConflictTheirs, _window, cx| {
                this.resolve_conflict(conflicts::ConflictSide::Theirs, cx)
            }))
            .on_action(cx.listener(|this, _: &ResolveConflictBoth, _window, cx| {
                this.resolve_conflict(conflicts::ConflictSide::Both, cx)
            }))
            .on_action(cx.listener(|this, _: &NextConflict, _window, cx| this.next_conflict(cx)))
            .on_action(cx.listener(Self::abort_merge_or_rebase))
            .on_action(cx.listener(Self::show_conflict_side_by_side))
            .on_action(cx.listener(Self::go_to_definition))
            .on_action(cx.listener(Self::trigger_completion))
            .on_action(cx.listener(Self::show_hover_at_caret))
            .on_action(cx.listener(Self::navigate_back))
            .on_action(cx.listener(Self::navigate_forward))
            .on_action(cx.listener(Self::open_goto_line))
            .on_action(cx.listener(Self::format_document))
            .on_action(cx.listener(Self::save_active))
            .on_action(cx.listener(Self::open_rename))
            .on_action(cx.listener(Self::open_inline_edit))
            .on_action(cx.listener(Self::toggle_todo_board))
            .on_action(cx.listener(Self::toggle_fleet_mode))
            .on_action(cx.listener(Self::toggle_chat_mode))
            .on_action(cx.listener(Self::new_chat))
            .on_action(cx.listener(Self::focus_captain))
            .on_action(cx.listener(Self::toggle_agent_full_screen))
            .on_action(cx.listener(Self::control_next))
            .on_action(cx.listener(Self::open_command_palette))
            .on_action(cx.listener(Self::open_shortcut_sheet))
            .on_action(cx.listener(Self::report_bug_action))
            .on_action(cx.listener(Self::open_logs_action))
            .on_action(cx.listener(Self::open_manual_action))
            .on_action(cx.listener(Self::open_settings_action))
            .on_action(cx.listener(Self::open_settings_json_action))
            .on_action(cx.listener(Self::about_action))
            .on_action(cx.listener(Self::open_usage_stats))
            .on_action(cx.listener(Self::show_usage_limits))
            .on_action(cx.listener(Self::copy_path_with_line))
            .on_action(cx.listener(Self::quote_selection_in_thread))
            .on_action(cx.listener(Self::close_all_tabs))
            .on_action(cx.listener(Self::toggle_pin_active_tab))
            .on_action(cx.listener(Self::open_in_vs_code))
            .on_action(cx.listener(Self::open_in_cursor))
            .on_action(cx.listener(Self::open_in_zed))
            .on_action(cx.listener(Self::open_in_terminal))
            .on_action(cx.listener(Self::show_ports))
            .on_action(cx.listener(Self::toggle_inbox))
            .on_action(cx.listener(Self::show_resources))
            .on_action(cx.listener(Self::show_cleanup))
            .on_action(cx.listener(Self::cleanup_task_action))
            .on_action(cx.listener(Self::check_for_updates_action))
            .on_action(cx.listener(Self::open_recent_action))
            .on_action(cx.listener(Self::open_dialog_action))
            .on_action(cx.listener(Self::open_localhost_preview))
            .on_action(cx.listener(Self::toggle_design_mode))
            .on_action(cx.listener(Self::toggle_web_inspector))
            .on_action(cx.listener(Self::open_html_in_web_tab))
            // macOS 標準のアプリ/ウィンドウ操作（メニューバー・M13）。cx は App へ deref。
            .on_action(cx.listener(|_, _: &Hide, _window, cx| cx.hide()))
            .on_action(cx.listener(|_, _: &HideOthers, _window, cx| cx.hide_other_apps()))
            .on_action(cx.listener(|_, _: &ShowAll, _window, cx| cx.unhide_other_apps()))
            .on_action(cx.listener(|_, _: &Minimize, window, _| window.minimize_window()))
            .on_action(cx.listener(|_, _: &Zoom, window, _| window.zoom_window()))
            .on_action(cx.listener(Self::open_ssh_host_picker))
            .on_action(cx.listener(Self::open_ssh_test_picker))
            .on_action(cx.listener(|this, _: &RegisterSshHost, window, cx| {
                this.open_ssh_register(window, cx)
            }))
            .on_action(cx.listener(Self::open_thread_history))
            .on_action(cx.listener(Self::continue_in_new_session))
            .on_action(cx.listener(Self::open_code_actions))
            .on_action(cx.listener(Self::find_references))
            .on_action(cx.listener(Self::open_diff_tab))
            .on_action(cx.listener(Self::open_review_tab))
            .on_action(cx.listener(|this, _: &NextHunk, _window, cx| this.step_hunk_header(1, cx)))
            .on_action(cx.listener(|this, _: &PrevHunk, _window, cx| this.step_hunk_header(-1, cx)))
            .on_action(cx.listener(Self::open_outline))
            .on_action(cx.listener(Self::open_workspace_symbols))
            .on_action(cx.listener(Self::next_diagnostic))
            .on_action(cx.listener(Self::prev_diagnostic))
            .on_action(cx.listener(Self::open_diagnostics_panel))
            .on_action(cx.listener(Self::toggle_split))
            .on_action(cx.listener(Self::toggle_git_panel))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::restore_closed_tab))
            .on_action(cx.listener(Self::select_next_tab))
            .on_action(cx.listener(Self::select_prev_tab))
            .on_action(cx.listener(Self::new_agent_thread))
            .on_action(cx.listener(|this, _: &NewThreadClaudeCode, _, cx| {
                this.new_agent_thread_with(editor_area::AGENT_THREAD_LABELS[0], cx)
            }))
            .on_action(cx.listener(|this, _: &NewThreadCodex, _, cx| {
                this.new_agent_thread_with(editor_area::AGENT_THREAD_LABELS[1], cx)
            }))
            .on_action(cx.listener(|this, _: &NewThreadCopilot, _, cx| {
                this.new_agent_thread_with(editor_area::AGENT_THREAD_LABELS[2], cx)
            }))
            .on_action(cx.listener(|this, _: &NewThreadQwenCode, _, cx| {
                this.new_agent_thread_with(editor_area::AGENT_THREAD_LABELS[3], cx)
            }))
            .on_action(cx.listener(|this, _: &NewThreadOpenCode, _, cx| {
                this.new_agent_thread_with(editor_area::AGENT_THREAD_LABELS[4], cx)
            }))
            .on_action(cx.listener(|this, _: &NewThreadKimi, _, cx| {
                this.new_agent_thread_with(editor_area::AGENT_THREAD_LABELS[5], cx)
            }))
            .on_action(cx.listener(|this, _: &NewThreadGrok, _, cx| {
                this.new_agent_thread_with(editor_area::AGENT_THREAD_LABELS[6], cx)
            }))
            .on_action(cx.listener(Self::select_next_thread))
            .on_action(cx.listener(Self::select_prev_thread))
            .on_action(cx.listener(Self::new_window))
            // ⌘1..9 = レールのプロジェクト N 番へ切替（窓内切替・ウィンドウモデル §5）。数えるのは
            // レールに出ている枠だけ（Task worktree は数えない・`switch_rail_project_flashed`）。
            .on_action(cx.listener(|this, _: &ActivateProject1, window, cx| {
                this.switch_rail_project_flashed(0, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateProject2, window, cx| {
                this.switch_rail_project_flashed(1, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateProject3, window, cx| {
                this.switch_rail_project_flashed(2, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateProject4, window, cx| {
                this.switch_rail_project_flashed(3, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateProject5, window, cx| {
                this.switch_rail_project_flashed(4, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateProject6, window, cx| {
                this.switch_rail_project_flashed(5, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateProject7, window, cx| {
                this.switch_rail_project_flashed(6, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateProject8, window, cx| {
                this.switch_rail_project_flashed(7, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateProject9, window, cx| {
                this.switch_rail_project_flashed(8, window, cx)
            }))
            // レール上下への循環切替（⌃⌘↑↓）。番号（⌘1..9）を覚えずに隣へ流せる。
            // 行き先を見ずに切り替えるキー操作なので、着地先の名前を中央にフラッシュする。
            .on_action(cx.listener(|this, _: &NextProject, window, cx| {
                this.switch_adjacent_project(1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PrevProject, window, cx| {
                this.switch_adjacent_project(-1, window, cx);
            }))
            // レールにフォーカスがある状態でどこかを押したら、作業面へフォーカスを返す。capture 相
            // なので、レール自身の bubble リスナー（rail_view.rs・レールへ focus し直す）より先に
            // 走る＝レール内クリックでは戻ってきて、レール外クリックでだけ実際に抜ける。
            // エディタ・端末・composer は自分でフォーカスを取るのでこの処理が無くても抜けるが、
            // statusbar やタブ列の空き地のような「押せるだけでフォーカスを取らない面」を押した後も
            // ↑/↓ がプロジェクトを動かし続けるのを防ぐ（フォーカスの迷子を作らない）。
            .capture_any_mouse_down(cx.listener(|this, _, window, cx| {
                if this.chrome.rail_focus.is_focused(window)
                    || this.chrome.threads_focus.is_focused(window)
                {
                    this.focus_session_surface(false, false, window, cx);
                    cx.notify(); // レールの面（bg2）を元に戻す
                }
            }))
            .on_mouse_move(cx.listener(Self::on_resize_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_resize_end))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_resize_end))
            // レール項目の擬似 tear-off（枠外ドロップ → 新窓・M13）。resize と独立のリスナー。
            .on_mouse_move(cx.listener(Self::on_rail_drag_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_rail_drag_end))
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.bg0)
            .border_2()
            .border_color(self.frame_accent())
            // 窓の角丸(10px・UI-SPEC §1.4)に枠を沿わせる。四角い枠だと隅が窓の丸みでクリップされ細く見える。
            .rounded(px(client_decorations::root_corner_radius(client_tiling)))
            .text_color(theme.fg0)
            .font_family(ui::ui_font(cx)) // UI の書体（既定 IBM Plex Sans JP・bin で bundle 済み・設定 `ui_font_family`）
            .text_size(px(12.5))
            .child(self.render_titlebar(cx))
            .child(if self.chat_mode() {
                // Chat モード: 一覧 + 会話 + 既存のエディタ領域（`chat_view.rs`）。
                self.render_chat(cx).into_any_element()
            } else if self.chrome.fleet_mode {
                // 編隊モード（mock の「編隊」ビュー・M14）: 通常の center/right dock を丸ごと置換。
                if self.chrome.fleet_repository.is_none() {
                    self.seed_fleet_cells(cx); // 初回（起動プローブ含む）は lanes で自動配置
                                               // 開発用: NECODER_FLEET_ADD=n で ＋Agent を n 回（新スレッド起動が複製しない検証）。
                    if let Ok(n) = std::env::var("NECODER_FLEET_ADD")
                        .unwrap_or_default()
                        .parse::<usize>()
                    {
                        for _ in 0..n {
                            self.add_fleet_agent(cx);
                        }
                    }
                }
                self.render_fleet(cx).into_any_element()
            } else {
                // 通常レイアウト。**AI 全画面（`agent_full_screen`）は中央のエディタを Agent に差し替える**
                // だけの面へ変更（2026-08-08 本人要望）。左ドック（ファイルブラウザ）と下ドック（ターミナル）は
                // 各自の ON/OFF に従わせ、冗長になる右の Agent ドックだけ畳む＝「全画面が全部を消す」のをやめる。
                // 純チャット（ファイルを見ない）にしたければ左ドックを OFF にすれば良い（明示操作に寄せる）。
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_rail(cx))
                    .when(self.chrome.show_left, |element| {
                        // 左カラムは herd / Todo ボード / git パネル / エクスプローラを切替（排他）。
                        let column = if self.chrome.show_herd {
                            self.render_herd_sidebar(window, cx)
                        } else if self.todo_panel.read(cx).open {
                            self.render_todo_board(cx)
                        } else if self.git_panel_open(cx) {
                            self.render_git_panel(cx)
                        } else {
                            self.render_explorer(cx).into_any_element()
                        };
                        element.child(column)
                    })
                    .child(if self.chrome.agent_full_screen {
                        self.render_agent_full_center(cx).into_any_element()
                    } else {
                        self.render_center(cx).into_any_element()
                    })
                    .when(
                        self.chrome.show_right && !self.chrome.agent_full_screen,
                        |element| element.child(self.render_agent_dock(cx)),
                    )
                    .into_any_element()
            })
            .child(self.render_statusbar(cx))
            // オーバーレイ（最前面）
            // どこからでも呼べる端末（O24・C13）。パレットやダイアログはこの上に出す。
            .children(self.render_floating_terminal(cx))
            .when_some(self.overlays.picker.clone(), |this, picker| {
                this.child(self.render_picker(picker, cx))
            })
            .children(self.render_search_panel(cx))
            .children(self.render_completion(cx))
            .children(self.render_hover(cx))
            .children(self.render_goto_line(cx))
            .children(self.render_rename_input(cx))
            .children(self.render_terminal_rename(cx))
            .children(self.render_statusbar_menu(cx))
            .children(self.render_task_details(cx))
            .children(self.render_conflict_view(cx))
            .children(self.render_ssh_register(cx))
            .children(self.render_inline_edit(cx))
            .children(self.render_ssh_input(cx))
            .children(self.render_askpass(window, cx))
            .children(self.render_code_actions(cx))
            .children(self.render_shortcut_sheet(cx))
            .children(self.render_about_modal(cx))
            .children(self.render_usage_popover(cx))
            .children(self.render_ports(cx))
            .children(self.render_inbox(cx))
            .children(self.render_resources(cx))
            .children(self.render_cleanup(cx))
            .children(self.render_usage_stats(cx))
            .children(self.render_thread_history(cx))
            .children(self.render_new_task_dialog(cx))
            .children(self.render_hunk_menu(cx))
            .children(self.render_toasts(cx))
            .children(self.render_color_picker(cx))
            .children(self.render_rail_menu(cx))
            .children(self.render_fleet_cell_menu(cx))
            .children(self.render_worktree_delete_dialog(cx))
            .children(self.render_quit_confirm(cx))
            .children(self.render_branch_menu(cx))
            .children(self.render_tab_menu(cx))
            .children(self.render_chat_menu(cx))
            .children(self.render_chat_delete_confirm(cx))
            .children(self.render_explorer_context_menu(cx))
            .children(self.render_explorer_discard_confirm(cx))
            .children(self.render_project_flash(cx)) // キーボード切替の行き先名フラッシュ
            .children(self.render_confetti(cx)); // 最前面（祝いの紙吹雪）
        client_decorations::wrap(root, window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// 台帳に古い形式の repository_id が残っていても、git に聞いた値を上書きしない（系譜が分かれない）。
    /// まだ聞いていない（空の）間だけ台帳の値を使う。
    #[test]
    fn stored_repository_id_does_not_override_git() {
        let space = |repository_id: &str| TaskSpace {
            id: SpaceId("space-main".to_string()),
            repository_id: repository_id.to_string(),
            title: SharedString::from("maxwell"),
            kind: SpaceKind::Integration,
            phase: TaskPhase::Planned,
            base_oid: None,
            head_oid: None,
            result_summary: None,
            created_at_ms: 0,
            linked: false,
            parent: None,
            captain_origin: false,
        };
        let record = storage::TaskSpaceRecord {
            id: "space-main".to_string(),
            repository_id: "local:/work/maxwell".to_string(),
            root: PathBuf::from("/work/maxwell"),
            branch: Some("main".to_string()),
            title: "maxwell".to_string(),
            kind: SpaceKind::Task,
            phase: TaskPhase::ReviewReady,
            base_oid: None,
            head_oid: None,
            result_summary: None,
            depends_on: Vec::new(),
            parent: None,
            created_at: 0,
            updated_at: 0,
        };

        let mut hydrated = space("local:/work/maxwell/.git");
        assert!(
            hydrated.overlay_stored(&record),
            "食い違いは台帳の書き直しを求める"
        );
        assert_eq!(hydrated.repository_id, "local:/work/maxwell/.git");
        assert!(
            hydrated.is_integration(),
            "メインの作業ツリーは Task にしない"
        );

        let mut restored = space("");
        assert!(
            !restored.overlay_stored(&record),
            "git 未確認なら書き直さない"
        );
        assert_eq!(restored.repository_id, "local:/work/maxwell");

        let mut same = space("local:/work/maxwell");
        assert!(!same.overlay_stored(&record), "一致していれば書き直さない");
    }

    /// 開いた後に `git init` されたフォルダ: git の状態を読み直すとリポジトリ ID が git の値に揃う
    /// （root の代用のままだと、後で切った Task が別リポジトリ扱いになり系譜から外れる）。
    /// 先張りはプロジェクトごとのパネル全部ではなく、見ている 1 枚だけに許す。全部に許すと、起動の
    /// たびにレールの数だけエージェントが立つ（2026-11-04: 13 プロジェクトで 13 本・約 5GB）。
    #[gpui::test]
    fn only_the_visible_project_panel_may_prewarm(cx: &mut gpui::TestAppContext) {
        let root = std::env::temp_dir().join(format!(
            "necoder_workspace_on_screen_{}_{}",
            std::process::id(),
            agent_panel::now_unix_ms()
        ));
        let roots: Vec<PathBuf> = ["a", "b", "c"].iter().map(|name| root.join(name)).collect();
        for path in &roots {
            std::fs::create_dir_all(path).unwrap();
        }
        let settings_path = root.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"onboarded":true,"agent_prewarm":false}"#,
        )
        .unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));

        let (workspace, cx) = cx
            .add_window_view(|_window, cx| Workspace::new(roots.clone(), Theme::dark(), None, cx));
        workspace.update_in(cx, |workspace, window, cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
            let on_screen = |workspace: &Workspace, cx: &App| -> Vec<bool> {
                workspace
                    .project_sessions
                    .sessions
                    .iter()
                    .map(|session| session.agent_panel.read(cx).is_on_screen())
                    .collect()
            };
            assert_eq!(
                on_screen(workspace, cx),
                vec![true, false, false],
                "起動直後は active だけ"
            );
            workspace.switch_project(2, window, cx);
            assert_eq!(
                on_screen(workspace, cx),
                vec![false, false, true],
                "切り替えたら行き先だけ"
            );
            workspace.set_chat_mode(true, window, cx);
            assert_eq!(
                on_screen(workspace, cx),
                vec![false, false, false],
                "Chat の間はプロジェクトのパネルを見ていない"
            );
            workspace.set_chat_mode(false, window, cx);
            assert_eq!(
                on_screen(workspace, cx),
                vec![false, false, true],
                "Chat を抜けたら戻る"
            );
        });
        std::fs::remove_dir_all(&root).ok();
    }

    #[gpui::test]
    fn repository_id_follows_git_init_after_opening(cx: &mut gpui::TestAppContext) {
        let base = std::env::temp_dir().join(format!(
            "necoder_repository_after_init_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let project = base.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let settings_path = base.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"onboarded":true,"agent_prewarm":false}"#,
        )
        .unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));
        let (workspace, cx) = cx.add_window_view(|_, cx| {
            Workspace::new(vec![project.clone()], Theme::dark(), None, cx)
        });
        cx.run_until_parked();
        let before = workspace.read_with(cx, |workspace, _| {
            workspace.project_sessions.projects[0]
                .task_space
                .repository_id
                .clone()
        });

        let git = |args: &[&str]| {
            child_process::command("git")
                .current_dir(&project)
                .args(args)
                .output()
                .expect("git 実行")
        };
        if !git(&["init", "-q", "-b", "main"]).status.success() {
            return; // git 無し環境はスキップ
        }
        let expected = workspace.read_with(cx, |workspace, _| {
            let worktree = &workspace.project_sessions.projects[0].worktree;
            project::repository_id_on(worktree.host().as_ref(), worktree.root())
        });
        assert_ne!(before, expected, "開いた時は git の値ではない");

        workspace.update(cx, |workspace, cx| workspace.refresh_git_status_for(0, cx));
        cx.run_until_parked();
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(
                workspace.project_sessions.projects[0]
                    .task_space
                    .repository_id,
                expected
            );
        });

        let _ = std::fs::remove_dir_all(&base);
    }

    /// Render 中の Host trait 呼び出しを local / remote の両方で検出する wrapper。
    /// 手元のファイルを「接続先」として見せる用途で、ほかの module のテストも使う。
    pub(super) struct RenderAuditHost {
        inner: Arc<dyn Host>,
        remote: bool,
        armed: AtomicBool,
        calls: AtomicUsize,
    }

    impl RenderAuditHost {
        pub(super) fn new(remote: bool) -> Self {
            Self {
                inner: host::LocalHost::shared(),
                remote,
                armed: AtomicBool::new(false),
                calls: AtomicUsize::new(0),
            }
        }

        fn arm(&self) {
            self.calls.store(0, Ordering::SeqCst);
            self.armed.store(true, Ordering::SeqCst);
        }

        fn disarm(&self) {
            self.armed.store(false, Ordering::SeqCst);
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }

        fn record(&self) {
            if self.armed.load(Ordering::SeqCst) {
                self.calls.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    impl Host for RenderAuditHost {
        fn id(&self) -> &str {
            self.record();
            if self.remote {
                "render-audit-remote"
            } else {
                "render-audit-local"
            }
        }

        fn display_name(&self) -> &str {
            self.record();
            if self.remote {
                "Render Audit Remote"
            } else {
                "Render Audit Local"
            }
        }

        fn is_remote(&self) -> bool {
            self.record();
            self.remote
        }

        fn project_uri(&self, path: &Path) -> Option<String> {
            self.record();
            self.remote
                .then(|| format!("ssh://render-audit{}", path.display()))
        }

        fn host_for_project(&self, path: &Path) -> anyhow::Result<Arc<dyn Host>> {
            self.record();
            self.inner.host_for_project(path)
        }

        fn canonicalize(&self, path: &Path) -> anyhow::Result<PathBuf> {
            self.record();
            self.inner.canonicalize(path)
        }

        fn metadata(&self, path: &Path) -> anyhow::Result<host::HostMetadata> {
            self.record();
            self.inner.metadata(path)
        }

        fn read_dir(&self, path: &Path) -> anyhow::Result<Vec<host::HostEntry>> {
            self.record();
            self.inner.read_dir(path)
        }

        fn read_file(&self, path: &Path) -> anyhow::Result<host::FileContent> {
            self.record();
            self.inner.read_file(path)
        }

        fn write_file(
            &self,
            path: &Path,
            bytes: &[u8],
            condition: host::WriteCondition,
        ) -> anyhow::Result<host::FileRevision> {
            self.record();
            self.inner.write_file(path, bytes, condition)
        }

        fn list_files(&self, root: &Path, limit: usize) -> anyhow::Result<Vec<PathBuf>> {
            self.record();
            self.inner.list_files(root, limit)
        }

        fn search_project(
            &self,
            root: &Path,
            spec: &host::TextSearchSpec,
            file_limit: usize,
        ) -> anyhow::Result<Vec<host::TextSearchHit>> {
            self.record();
            self.inner.search_project(root, spec, file_limit)
        }

        fn run_command(&self, spec: &host::CommandSpec) -> anyhow::Result<host::CommandOutput> {
            self.record();
            self.inner.run_command(spec)
        }

        fn spawn_process(&self, spec: &host::CommandSpec) -> anyhow::Result<host::HostProcess> {
            self.record();
            self.inner.spawn_process(spec)
        }

        fn terminal_launch(&self, cwd: &Path) -> anyhow::Result<Option<host::TerminalLaunch>> {
            self.record();
            self.inner.terminal_launch(cwd)
        }
    }

    /// I/O メソッド（往復が発生するもの）だけを数える audit host。
    ///
    /// `id()` / `is_remote()` のような**メモリ上の属性**は数えない。この 2 種類を混ぜると
    /// 「UI スレッドで host を触ったか」ではなく「host という語に触れたか」を測ることになる。
    struct BlockingIoAuditHost {
        inner: Arc<dyn Host>,
        io_calls: AtomicUsize,
        /// 呼ばれたメソッド名。落ちたときに「どこが往復したか」をそのまま出すため。
        seen: std::sync::Mutex<Vec<&'static str>>,
    }

    impl BlockingIoAuditHost {
        fn new() -> Self {
            Self {
                inner: host::LocalHost::shared(),
                io_calls: AtomicUsize::new(0),
                seen: std::sync::Mutex::new(Vec::new()),
            }
        }

        fn io_calls(&self) -> usize {
            self.io_calls.load(Ordering::SeqCst)
        }

        fn seen(&self) -> String {
            let seen = self.seen.lock().unwrap();
            let mut counts: Vec<(&str, usize)> = Vec::new();
            for name in seen.iter() {
                match counts.iter_mut().find(|(existing, _)| existing == name) {
                    Some((_, count)) => *count += 1,
                    None => counts.push((name, 1)),
                }
            }
            counts
                .into_iter()
                .map(|(name, count)| format!("{name}×{count}"))
                .collect::<Vec<_>>()
                .join(", ")
        }

        fn record_io(&self, what: &'static str) {
            self.io_calls.fetch_add(1, Ordering::SeqCst);
            if let Ok(mut seen) = self.seen.lock() {
                seen.push(what);
            }
        }
    }

    impl Host for BlockingIoAuditHost {
        fn id(&self) -> &str {
            "blocking-io-audit"
        }

        fn display_name(&self) -> &str {
            "Blocking IO Audit"
        }

        /// remote を名乗る＝ UI スレッドで触ってはいけない host。
        fn is_remote(&self) -> bool {
            true
        }

        fn project_uri(&self, path: &Path) -> Option<String> {
            Some(format!("ssh://blocking-io-audit{}", path.display()))
        }

        fn host_for_project(&self, path: &Path) -> anyhow::Result<Arc<dyn Host>> {
            self.inner.host_for_project(path)
        }

        fn canonicalize(&self, path: &Path) -> anyhow::Result<PathBuf> {
            self.record_io("canonicalize");
            self.inner.canonicalize(path)
        }

        fn metadata(&self, path: &Path) -> anyhow::Result<host::HostMetadata> {
            self.record_io("metadata");
            self.inner.metadata(path)
        }

        fn read_dir(&self, path: &Path) -> anyhow::Result<Vec<host::HostEntry>> {
            self.record_io("read_dir");
            self.inner.read_dir(path)
        }

        fn read_file(&self, path: &Path) -> anyhow::Result<host::FileContent> {
            self.record_io("read_file");
            self.inner.read_file(path)
        }

        fn write_file(
            &self,
            path: &Path,
            bytes: &[u8],
            condition: host::WriteCondition,
        ) -> anyhow::Result<host::FileRevision> {
            self.record_io("write_file");
            self.inner.write_file(path, bytes, condition)
        }

        fn list_files(&self, root: &Path, limit: usize) -> anyhow::Result<Vec<PathBuf>> {
            self.record_io("list_files");
            self.inner.list_files(root, limit)
        }

        fn search_project(
            &self,
            root: &Path,
            spec: &host::TextSearchSpec,
            file_limit: usize,
        ) -> anyhow::Result<Vec<host::TextSearchHit>> {
            self.record_io("search_project");
            self.inner.search_project(root, spec, file_limit)
        }

        fn run_command(&self, spec: &host::CommandSpec) -> anyhow::Result<host::CommandOutput> {
            self.record_io("run_command");
            self.inner.run_command(spec)
        }

        fn spawn_process(&self, spec: &host::CommandSpec) -> anyhow::Result<host::HostProcess> {
            self.record_io("spawn_process");
            self.inner.spawn_process(spec)
        }

        fn terminal_launch(&self, cwd: &Path) -> anyhow::Result<Option<host::TerminalLaunch>> {
            self.record_io("terminal_launch");
            self.inner.terminal_launch(cwd)
        }
    }

    /// **プロジェクト切替のハンドラは host への往復を 1 回も起こさない**（2026-09-05 の
    /// 20 秒ハング再発防止）。
    ///
    /// gpui のテスト executor は決定的で、`run_until_parked` を呼ぶまで背景タスクが進まない。
    /// だから「`switch_project` から戻った直後の I/O 回数」＝**UI スレッドが払った往復の数**
    /// になる。ここが 0 でなければ、その往復ぶんアプリは固まる。
    /// 併せて、parked 後には実際に列挙が起きていることも確かめる（背景へ移しただけで
    /// 仕事を落としていないこと）。
    #[gpui::test]
    fn switching_to_a_remote_project_never_blocks_the_ui_thread(cx: &mut gpui::TestAppContext) {
        let root = std::env::temp_dir().join(format!(
            "necoder_workspace_blocking_io_audit_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("audit.txt"), "blocking io audit\n").unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));

        let audit = Arc::new(BlockingIoAuditHost::new());
        let sources = vec![
            ProjectSource::new(host::LocalHost::shared(), root.clone()),
            ProjectSource::new(audit.clone(), root.clone()),
        ];
        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new_sources(sources, Theme::dark(), None, cx)
        });
        cx.run_until_parked();

        let before = audit.io_calls();
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.switch_project(1, window, cx);
        });
        assert_eq!(
            audit.io_calls(),
            before,
            "切替ハンドラが UI スレッドで host I/O を呼んでいる（remote では SSH の往復＝そのぶん固まる）"
        );

        cx.run_until_parked();
        assert!(
            audit.io_calls() > before,
            "背景でも列挙が走っていない（仕事ごと落ちている）"
        );

        // 他のテストと同じ teardown race 回避（watcher を root 削除より先に落とす）。
        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        let _ = std::fs::remove_dir_all(root);
    }

    /// **エクスプローラのフォルダ展開は host への往復を 1 回も起こさない**（2026-09-07）。
    ///
    /// ツリー再構築は 14 箇所から UI スレッドで `read_dir` を呼んでいた（展開・監視イベント・
    /// リネーム・ブランチ切替のたび）。remote ではディレクトリ 1 つが SSH 1 往復で、
    /// sleep 復帰直後はそこに再接続待ちがそのまま乗る。`switch_project` のテストと同じく、
    /// ハンドラから戻った直後の I/O 回数が 0 であることと、parked 後に展開結果が届いている
    /// ことを見る。
    #[gpui::test]
    fn expanding_a_remote_directory_never_blocks_the_ui_thread(cx: &mut gpui::TestAppContext) {
        let root = std::env::temp_dir().join(format!(
            "necoder_workspace_explorer_io_audit_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/leaf.txt"), "explorer io audit\n").unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));

        let audit = Arc::new(BlockingIoAuditHost::new());
        let sources = vec![
            ProjectSource::new(host::LocalHost::shared(), root.clone()),
            ProjectSource::new(audit.clone(), root.clone()),
        ];
        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new_sources(sources, Theme::dark(), None, cx)
        });
        cx.run_until_parked();
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.switch_project(1, window, cx);
        });
        cx.run_until_parked();

        // Worktree は root を正規化する（/var → /private/var）ので、slot が持つ root から組む。
        let sub = workspace.read_with(cx, |workspace, _cx| {
            workspace
                .active_slot()
                .expect("remote slot がアクティブ")
                .worktree
                .root()
                .join("sub")
        });
        let before = audit.io_calls();
        workspace.update_in(cx, |workspace, _window, cx| {
            workspace.toggle_dir(sub.clone(), cx);
        });
        assert_eq!(
            audit.io_calls(),
            before,
            "フォルダ展開が UI スレッドで host I/O を呼んでいる（remote では SSH の往復＝そのぶん固まる）: {}",
            audit.seen()
        );

        cx.run_until_parked();
        assert!(
            audit.io_calls() > before,
            "背景でも列挙が走っていない（仕事ごと落ちている）"
        );
        let rows = workspace.read_with(cx, |workspace, _cx| {
            workspace
                .active_slot()
                .expect("remote slot がアクティブ")
                .explorer
                .rows
                .iter()
                .map(|row| row.path.clone())
                .collect::<Vec<_>>()
        });
        assert!(
            rows.iter().any(|path| path.ends_with("sub/leaf.txt")),
            "背景で読んだ展開結果がツリーに反映されていない: {rows:?}"
        );

        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        let _ = std::fs::remove_dir_all(root);
    }

    /// **remote のプロジェクトをレールへ足すとき、UI スレッドで host に触らない**（2026-09-07）。
    /// `Worktree::with_host`（canonicalize / metadata / .gitignore）と git の問い合わせは
    /// 再接続が要る場面ではそのぶん固まるので、全部背景で済ませてから slot にする。
    #[gpui::test]
    fn adding_a_remote_project_to_the_rail_never_blocks_the_ui_thread(
        cx: &mut gpui::TestAppContext,
    ) {
        let root = std::env::temp_dir().join(format!(
            "necoder_workspace_rail_add_io_audit_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let local = root.join("local");
        let remote = root.join("remote");
        std::fs::create_dir_all(&local).unwrap();
        std::fs::create_dir_all(&remote).unwrap();
        std::fs::write(remote.join("leaf.txt"), "rail add audit\n").unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));

        let audit = Arc::new(BlockingIoAuditHost::new());
        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new(vec![local.clone()], Theme::dark(), None, cx)
        });
        cx.run_until_parked();

        let before = audit.io_calls();
        workspace.update_in(cx, |workspace, _window, cx| {
            workspace.open_folder_in_rail(audit.clone(), remote.clone(), None, cx);
        });
        assert_eq!(
            audit.io_calls(),
            before,
            "レールへの追加が UI スレッドで host I/O を呼んでいる（remote では SSH の往復＝そのぶん固まる）: {}",
            audit.seen()
        );

        cx.run_until_parked();
        assert!(
            audit.io_calls() > before,
            "背景でも worktree を開いていない（仕事ごと落ちている）"
        );
        let roots = workspace.read_with(cx, |workspace, _cx| {
            workspace
                .project_sessions
                .projects
                .iter()
                .map(|slot| slot.worktree.root().to_path_buf())
                .collect::<Vec<_>>()
        });
        assert_eq!(
            roots.len(),
            2,
            "remote slot がレールに載っていない: {roots:?}"
        );
        assert!(
            roots[1].ends_with("remote"),
            "背景で開いた worktree が slot になっていない: {roots:?}"
        );

        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        let _ = std::fs::remove_dir_all(root);
    }

    /// **分割ペイン（⌘\\）は remote のファイルを UI スレッドで読まない**（2026-09-07）。
    #[gpui::test]
    fn splitting_a_remote_file_never_blocks_the_ui_thread(cx: &mut gpui::TestAppContext) {
        let root = std::env::temp_dir().join(format!(
            "necoder_workspace_split_io_audit_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("leaf.txt");
        std::fs::write(&file, "split audit\n").unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));

        let audit = Arc::new(BlockingIoAuditHost::new());
        let sources = vec![ProjectSource::new(audit.clone(), root.clone())];
        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new_sources(sources, Theme::dark(), None, cx)
        });
        cx.run_until_parked();
        // Worktree は root を正規化する（/var → /private/var）ので、slot が持つ root から組む。
        let file = workspace.read_with(cx, |workspace, _cx| {
            workspace
                .active_slot()
                .expect("remote slot がアクティブ")
                .worktree
                .root()
                .join("leaf.txt")
        });
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.restore_open_file(&[RestoredTabs::single(file.clone())], window, cx);
        });
        cx.run_until_parked();
        assert_eq!(
            workspace.read_with(cx, |workspace, _cx| workspace.active_tab_path()),
            Some(file.clone()),
            "タブが復元されていない"
        );

        let before = audit.io_calls();
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.toggle_split(&SplitRight, window, cx);
        });
        assert_eq!(
            audit.io_calls(),
            before,
            "分割が UI スレッドで host I/O を呼んでいる: {}",
            audit.seen()
        );
        cx.run_until_parked();
        assert!(
            workspace.read_with(cx, |workspace, _cx| workspace.split_editor.is_some()),
            "背景で読んだ後に分割ペインが開いていない"
        );

        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        let _ = std::fs::remove_dir_all(root);
    }

    /// **前回状態からの復元は、窓を作る時点で host に一切触らない**（2026-09-06）。
    ///
    /// 以前は remote project 1 件につき、接続に加えて root の正規化・ディレクトリ確認・
    /// `.gitignore` 読み込みで往復していた。全部 UI スレッドで、窓が出る前に。
    /// gpui のテスト executor は決定的なので、`run_until_parked` の前の呼び出し回数が
    /// そのまま「窓を出すまでに払った往復」になる。
    #[gpui::test]
    fn restored_projects_touch_no_host_before_the_window_is_up(cx: &mut gpui::TestAppContext) {
        let root = std::env::temp_dir().join(format!(
            "necoder_workspace_restore_audit_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("audit.txt"), "restore audit\n").unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));

        let audit = Arc::new(BlockingIoAuditHost::new());
        let sources = vec![ProjectSource::restored(audit.clone(), root.clone())];
        // 「窓を組み立てている最中」だけを測る。背景タスクがいつ走るかに影響されないよう、
        // 構築が返った直後の値をその場で控える（parked 後に見ると背景ぶんが混ざる）。
        let during_construction = Arc::new(AtomicUsize::new(0));
        let probe = during_construction.clone();
        let probed = audit.clone();
        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            let workspace = Workspace::new_sources(sources, Theme::dark(), None, cx);
            probe.store(probed.io_calls(), Ordering::SeqCst);
            workspace
        });
        assert_eq!(
            during_construction.load(Ordering::SeqCst),
            0,
            "復元した remote project を開くのに host へ問い合わせている（窓が出る前に固まる）: {}",
            audit.seen()
        );

        cx.run_until_parked();
        assert!(
            audit.io_calls() > 0,
            "窓が出た後の埋め戻しが走っていない（中身が永久に空になる）"
        );

        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn active_index_after_removal_shifts_correctly() {
        // [A,B,C,D] active=C(2)
        // 前を消す（A・0）→ 後ろが 1 つ前へ = index 1（C）。
        assert_eq!(active_index_after_removal(2, 0, 3), 1);
        // 後ろを消す（D・3）→ active 不変（C）。
        assert_eq!(active_index_after_removal(2, 3, 3), 2);
        // active 自身を消す（C・2、末尾でない）→ 同 index（次に繰り上がる D）。
        assert_eq!(active_index_after_removal(2, 2, 3), 2);
        // 末尾かつ active を消す（D・3 of [A,B,C,D]）→ 1 つ前（C=2）。
        assert_eq!(active_index_after_removal(3, 3, 3), 2);
        // 先頭 active を消す（A・0）→ 0（次に繰り上がる B）。
        assert_eq!(active_index_after_removal(0, 0, 3), 0);
        // 2 枚から active(1) を消す → 0。
        assert_eq!(active_index_after_removal(1, 1, 1), 0);
    }

    #[test]
    fn project_switch_only_selects_an_existing_different_session() {
        assert_eq!(active_index_after_switch(0, 1, 2), Some(1));
        assert_eq!(active_index_after_switch(1, 0, 2), Some(0));
        assert_eq!(active_index_after_switch(1, 1, 2), None);
        assert_eq!(active_index_after_switch(0, 2, 2), None);
    }

    #[gpui::test]
    fn project_switch_preserves_dirty_undo_and_child_entities(cx: &mut gpui::TestAppContext) {
        let root =
            std::env::temp_dir().join(format!("necoder_workspace_switch_{}", std::process::id()));
        let project_a = root.join("a");
        let project_b = root.join("b");
        let file_a = project_a.join("a.txt");
        let file_b = project_b.join("b.txt");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&project_a).unwrap();
        std::fs::create_dir_all(&project_b).unwrap();
        std::fs::write(&file_a, "fn a() {}\n").unwrap();
        std::fs::write(&file_b, "fn b() {}\n").unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));

        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new(
                vec![project_a.clone(), project_b.clone()],
                Theme::dark(),
                None,
                cx,
            )
        });
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.restore_open_file(
                &[
                    RestoredTabs::single(file_a.clone()),
                    RestoredTabs::single(file_b.clone()),
                ],
                window,
                cx,
            );
        });

        let editor_a = workspace.read_with(cx, |workspace, _cx| {
            workspace.active_editor().expect("project A editor")
        });
        editor_a.update(cx, |editor, cx| editor.insert_text("dirty_", cx));
        assert!(editor_a.read_with(cx, |editor, _| editor.buffer().is_dirty()));
        assert!(editor_a.read_with(cx, |editor, _| editor.buffer().text().starts_with("dirty_")));

        let entities_a = workspace.update_in(cx, |workspace, _window, cx| {
            let session = &workspace.project_sessions.sessions[0];
            let terminal_dock = session.terminal_dock.clone();
            let terminal = terminal_dock.update(cx, |dock, cx| dock.ensure_active_test(cx));
            (
                session.agent_panel.entity_id(),
                session.explorer.entity_id(),
                session.git_panel.entity_id(),
                session.todo_panel.entity_id(),
                session.tests_dock.entity_id(),
                terminal_dock.entity_id(),
                terminal.entity_id(),
            )
        });

        workspace.update_in(cx, |workspace, window, cx| {
            workspace.switch_project(1, window, cx);
        });
        let entities_b = workspace.update_in(cx, |workspace, _window, cx| {
            let session = &workspace.project_sessions.sessions[1];
            let terminal_dock = session.terminal_dock.clone();
            let terminal = terminal_dock.update(cx, |dock, cx| dock.ensure_active_test(cx));
            (
                session.agent_panel.entity_id(),
                session.explorer.entity_id(),
                session.git_panel.entity_id(),
                session.todo_panel.entity_id(),
                session.tests_dock.entity_id(),
                terminal_dock.entity_id(),
                terminal.entity_id(),
            )
        });
        assert_ne!(
            entities_a, entities_b,
            "projects must not share child entities"
        );

        workspace.update_in(cx, |workspace, window, cx| {
            workspace.switch_project(0, window, cx);
        });
        let (returned_editor, returned_entities) =
            workspace.update_in(cx, |workspace, _window, cx| {
                let session = &workspace.project_sessions.sessions[0];
                let terminal_dock = session.terminal_dock.clone();
                let terminal = terminal_dock.update(cx, |dock, cx| dock.ensure_active_test(cx));
                (
                    workspace
                        .active_editor()
                        .expect("returned project A editor"),
                    (
                        session.agent_panel.entity_id(),
                        session.explorer.entity_id(),
                        session.git_panel.entity_id(),
                        session.todo_panel.entity_id(),
                        session.tests_dock.entity_id(),
                        terminal_dock.entity_id(),
                        terminal.entity_id(),
                    ),
                )
            });
        assert_eq!(returned_editor.entity_id(), editor_a.entity_id());
        assert_eq!(returned_entities, entities_a);
        assert!(
            returned_editor.read_with(cx, |editor, _| editor.buffer().text().starts_with("dirty_"))
        );

        let editor_focus = returned_editor.read_with(cx, |editor, cx| editor.focus_handle(cx));
        cx.update(|window, cx| {
            window.focus(&editor_focus, cx);
            editor_focus.dispatch_action(&editor_view::Undo, window, cx);
        });
        assert_eq!(
            returned_editor.read_with(cx, |editor, _| editor.buffer().text()),
            "fn a() {}\n",
            "undo history must survive A → B → A",
        );

        // 監視先を消す前に notify watcher を全セッション分落とす。監視中の root を
        // 削除したまま process teardown に入ると、fsevents スレッドのデストラクタが
        // panic → SIGABRT する race がある（フルスイート並列実行時のみ顕在化）。
        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        let _ = std::fs::remove_dir_all(root);
    }

    /// PDF は OS のビューアを載せた表示専用タブとして開くこと。
    /// 以前はテキスト経路へ落ちて UTF-8 デコードに失敗し、**タブが 1 枚も開かず無反応**だった。
    #[cfg_attr(
        target_os = "linux",
        ignore = "Linux は WebView を持たない（WebKitGTK を引かない判断・webview_view::is_supported）"
    )]
    #[gpui::test]
    fn opening_a_pdf_gives_a_native_viewer_tab_not_a_text_buffer(cx: &mut gpui::TestAppContext) {
        let root = std::env::temp_dir().join(format!("necoder_pdf_tab_{}", std::process::id()));
        let project = root.join("papers");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&project).unwrap();
        let pdf = project.join("spec.pdf");
        // 先頭のバイナリコメントを含む最小の PDF。ここが UTF-8 として読めないのが要点。
        std::fs::write(&pdf, b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n%%EOF\n").unwrap();
        assert!(
            String::from_utf8(std::fs::read(&pdf).unwrap()).is_err(),
            "テキストとしては読めないファイルであることが前提"
        );
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));
        // テスト窓は raw window handle を持たない＝ネイティブ子ビューは作れない（生成だけ黙らせる）。
        ::webview_view::disable_native_webviews_for_tests();

        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new(vec![project.clone()], Theme::dark(), None, cx)
        });
        workspace.update_in(cx, |workspace, window, cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
            workspace.restore_open_file(&[RestoredTabs::single(pdf.clone())], window, cx);

            let tab = workspace
                .tabs
                .get(workspace.active_tab)
                .expect("PDF タブが 1 枚開く");
            assert_eq!(tab.path, pdf);
            let view = tab.pdf().expect("PDF タブは PdfView を持つ");
            assert!(
                view.read(cx).has_native_viewer(),
                "ローカル PDF は OS のビューアに載せる（macOS / Windows）"
            );
            assert!(
                workspace.active_editor().is_none(),
                "PDF はテキストバッファを作らない（編集・保存・LSP の対象外）"
            );
            assert!(!tab.is_dirty(cx), "表示専用タブに未保存変更は無い");
        });
        let _ = std::fs::remove_dir_all(root);
    }

    /// HTML プレビュー中に GPUI 側をクリックしたら、ネイティブ WebView が握っている OS の
    /// キーボードフォーカスが GPUI へ返ること（返らないと IME＝日本語が WebView 側に吸われる）。
    #[gpui::test]
    fn clicking_outside_the_html_preview_returns_key_focus(cx: &mut gpui::TestAppContext) {
        let root =
            std::env::temp_dir().join(format!("necoder_preview_focus_{}", std::process::id()));
        let project = root.join("site");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&project).unwrap();
        let page = project.join("page.html");
        std::fs::write(&page, "<h1>hi</h1>\n").unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));
        // テスト窓は raw window handle を持たない＝ネイティブ子ビューは作れない。
        // 作らせずに、フォーカス受け渡しの配線だけを通す。
        ::webview_view::disable_native_webviews_for_tests();

        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new(vec![project.clone()], Theme::dark(), None, cx)
        });
        let editor = workspace.update_in(cx, |workspace, window, cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
            workspace.restore_open_file(&[RestoredTabs::single(page.clone())], window, cx);
            workspace.active_editor().expect("HTML タブが開く")
        });

        // 先に 1 度クリックして描画とフォーカス追跡を落ち着かせる。こうしないと、この後の
        // assert が「描画時のフォーカス変化」経路でも通ってしまい、クリック経路を見ていない。
        cx.simulate_mouse_down(
            point(px(200.), px(400.)),
            MouseButton::Left,
            gpui::Modifiers::none(),
        );

        // プレビュー表示 + タブ選択でプレビューへキーを渡した状態を作る。
        workspace.update_in(cx, |_workspace, _window, cx| {
            editor.update(cx, |editor, cx| {
                editor.set_rendered_html(true, cx);
                editor.set_surface_active(true, true, cx);
            });
        });
        assert!(
            editor.read_with(cx, |editor, cx| editor.html_preview_wants_key_focus(cx)),
            "プレビューを選んだ時点ではプレビューがキーを持つ"
        );

        // GPUI 側でクリックが起きた ＝ WebView の外。キーは GPUI に戻る。
        cx.simulate_mouse_down(
            point(px(200.), px(400.)),
            MouseButton::Left,
            gpui::Modifiers::none(),
        );
        assert!(
            !editor.read_with(cx, |editor, cx| editor.html_preview_wants_key_focus(cx)),
            "GPUI 側のクリックで OS のキーボードフォーカスが返らない＝ composer に日本語が入らない"
        );

        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        let _ = std::fs::remove_dir_all(&root);
    }

    /// オーバーレイ（⌘⇧P など）を開いている間は HTML プレビューのネイティブ子ビューを隠すこと。
    /// OS 子ビューは GPUI 描画より常に手前なので、隠さないとパレットが読めない・押せない
    /// （2026-09-13 本人報告）。閉じたら戻ること（隠しっぱなしは「プレビューが消えた」になる）。
    #[gpui::test]
    fn overlays_hide_the_html_preview_while_they_are_open(cx: &mut gpui::TestAppContext) {
        let root =
            std::env::temp_dir().join(format!("necoder_preview_overlay_{}", std::process::id()));
        let project = root.join("site");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&project).unwrap();
        let page = project.join("page.html");
        std::fs::write(&page, "<h1>hi</h1>\n").unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));
        ::webview_view::disable_native_webviews_for_tests();

        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new(vec![project.clone()], Theme::dark(), None, cx)
        });
        let editor = workspace.update_in(cx, |workspace, window, cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
            workspace.restore_open_file(&[RestoredTabs::single(page.clone())], window, cx);
            let editor = workspace.active_editor().expect("HTML タブが開く");
            editor.update(cx, |editor, cx| {
                editor.set_rendered_html(true, cx);
                editor.set_surface_active(true, true, cx);
            });
            editor
        });
        cx.run_until_parked();
        assert!(
            editor.read_with(cx, |editor, cx| editor.html_preview_is_active(cx)),
            "プレビュー選択中はネイティブ子ビューが出ている"
        );

        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_command_palette(&CommandPalette, window, cx);
        });
        cx.run_until_parked();
        assert!(
            !editor.read_with(cx, |editor, cx| editor.html_preview_is_active(cx)),
            "オーバーレイ中にネイティブ子ビューを残すと、手前に居座ってパレットを隠す"
        );
        assert!(
            !editor.read_with(cx, |editor, cx| editor.html_preview_wants_key_focus(cx)),
            "隠す時はキーボードフォーカスも GPUI へ返す（パレットに日本語が入らない事故を防ぐ）"
        );

        workspace.update_in(cx, |workspace, window, cx| {
            workspace.close_picker(window, cx);
        });
        cx.run_until_parked();
        assert!(
            editor.read_with(cx, |editor, cx| editor.html_preview_is_active(cx)),
            "閉じたらプレビューは戻る"
        );

        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        let _ = std::fs::remove_dir_all(&root);
    }

    /// ⌘W / × で閉じたタブが再起動で戻らないこと。窓セッション行（necoder.db）まで往復して見る。
    /// 「閉じたはずのタブが復活する」報告の再現用（2026-09-10）。
    #[gpui::test]
    fn closed_tabs_do_not_come_back_after_restart(cx: &mut gpui::TestAppContext) {
        let root =
            std::env::temp_dir().join(format!("necoder_tab_close_persist_{}", std::process::id()));
        let project_a = root.join("a");
        let project_b = root.join("b");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&project_a).unwrap();
        std::fs::create_dir_all(&project_b).unwrap();
        let a1 = project_a.join("a1.txt");
        let a2 = project_a.join("a2.txt");
        let a3 = project_a.join("a3.txt");
        let b1 = project_b.join("b1.txt");
        let b2 = project_b.join("b2.txt");
        for path in [&a1, &a2, &a3, &b1, &b2] {
            std::fs::write(path, "x\n").unwrap();
        }
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));

        let storage = storage::Storage::open(&root.join("necoder.db")).unwrap();
        let persistence = WindowPersistence {
            storage: Some(storage.clone()),
            window_id: Some("w1".to_string()),
        };
        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new(
                vec![project_a.clone(), project_b.clone()],
                Theme::dark(),
                Some(persistence),
                cx,
            )
        });
        workspace.update_in(cx, |workspace, window, cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
            workspace.restore_open_file(
                &[
                    RestoredTabs {
                        files: vec![a1.clone(), a2.clone(), a3.clone()],
                        active: 0,
                        pinned: Vec::new(),
                    },
                    RestoredTabs {
                        files: vec![b1.clone(), b2.clone()],
                        active: 0,
                        pinned: Vec::new(),
                    },
                ],
                window,
                cx,
            );
            assert_eq!(workspace.tabs.len(), 3, "A のタブが 3 枚開く");

            // A の真ん中を閉じる。
            workspace.close_tab_at(1, window, cx);
            assert_eq!(workspace.tabs.len(), 2);

            // B へ切替（遅延復元） → 1 枚閉じる → A へ戻る。
            workspace.switch_project(1, window, cx);
            assert_eq!(workspace.tabs.len(), 2, "B のタブが遅延復元される");
            workspace.close_tab_at(0, window, cx);
            workspace.switch_project(0, window, cx);

            // ⌘Q 相当（同期 flush）。
            workspace.flush_window_session_for_quit();
        });

        let rows = storage.claim_window_sessions().unwrap();
        assert_eq!(rows.len(), 1, "窓セッションは 1 行");
        let (projects, _active) =
            crate::persistence::decode_window_session(&rows[0].1).expect("復元できる");
        assert_eq!(
            projects[0].open_files,
            vec![a1, a3],
            "A: 閉じたタブが窓セッションに残ってはいけない"
        );
        assert_eq!(
            projects[1].open_files,
            vec![b2],
            "B: 閉じたタブが窓セッションに残ってはいけない"
        );

        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        drop(storage);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// タブメニューの「他のタブを閉じる」「右側のタブを閉じる」が、押したタブを残すこと。
    /// 後ろから閉じるので添字がずれない — ここが崩れると別のファイルが消える。
    #[gpui::test]
    fn the_tab_menu_closes_the_tabs_it_names(cx: &mut gpui::TestAppContext) {
        let root =
            std::env::temp_dir().join(format!("necoder_tab_menu_close_{}", std::process::id()));
        let project = root.join("a");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&project).unwrap();
        let files: Vec<PathBuf> = (1..=4)
            .map(|index| project.join(format!("f{index}.txt")))
            .collect();
        for path in &files {
            std::fs::write(path, "x\n").unwrap();
        }
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));

        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new(vec![project.clone()], Theme::dark(), None, cx)
        });
        workspace.update_in(cx, |workspace, window, cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
            workspace.restore_open_file(
                &[RestoredTabs {
                    files: files.clone(),
                    active: 0,
                    pinned: Vec::new(),
                }],
                window,
                cx,
            );
            assert_eq!(workspace.tabs.len(), 4);

            // 2 枚目（添字 1）を基点に右側を閉じる → f1, f2 が残る。
            workspace.close_tabs_to_right(1, window, cx);
            let left: Vec<PathBuf> = workspace.tabs.iter().map(|tab| tab.path.clone()).collect();
            assert_eq!(left, vec![files[0].clone(), files[1].clone()]);

            // 残った 2 枚目だけを残す → f2 のみ・それがアクティブ。
            workspace.close_other_tabs(1, window, cx);
            let left: Vec<PathBuf> = workspace.tabs.iter().map(|tab| tab.path.clone()).collect();
            assert_eq!(left, vec![files[1].clone()]);
            assert_eq!(workspace.active_tab, 0);

            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 窓の × を押した直後でも、直前に閉じたタブの保存が落ちないこと。
    #[gpui::test]
    fn closing_the_window_does_not_drop_the_pending_tab_save(cx: &mut gpui::TestAppContext) {
        let root =
            std::env::temp_dir().join(format!("necoder_tab_close_window_{}", std::process::id()));
        let project_a = root.join("a");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&project_a).unwrap();
        let a1 = project_a.join("a1.txt");
        let a2 = project_a.join("a2.txt");
        let a3 = project_a.join("a3.txt");
        for path in [&a1, &a2, &a3] {
            std::fs::write(path, "x\n").unwrap();
        }
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));

        let storage = storage::Storage::open(&root.join("necoder.db")).unwrap();
        let persistence = WindowPersistence {
            storage: Some(storage.clone()),
            window_id: Some("w1".to_string()),
        };
        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new(
                vec![project_a.clone()],
                Theme::dark(),
                Some(persistence),
                cx,
            )
        });
        workspace.update_in(cx, |workspace, window, cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
            workspace.restore_open_file(
                &[RestoredTabs {
                    files: vec![a1.clone(), a2.clone(), a3.clone()],
                    active: 0,
                    pinned: Vec::new(),
                }],
                window,
                cx,
            );
        });
        cx.run_until_parked(); // 3 枚の状態が DB へ落ちる

        // タブを閉じ、書き手が走る前に窓の × を押す。
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.close_tab_at(1, window, cx);
            workspace.mark_window_closed();
        });
        cx.run_until_parked();

        let rows = storage.claim_window_sessions().unwrap();
        let (projects, _active) =
            crate::persistence::decode_window_session(&rows[0].1).expect("復元できる");
        assert_eq!(
            projects[0].open_files,
            vec![a1, a3],
            "窓を閉じる直前のタブ操作が保存されていない"
        );

        drop(storage);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 開けなくなったプロジェクト（消えた worktree など）が混ざっていても、
    /// タブ列が別プロジェクトへずれて復元されないこと。
    #[gpui::test]
    fn a_missing_project_does_not_shift_restored_tabs(cx: &mut gpui::TestAppContext) {
        let root =
            std::env::temp_dir().join(format!("necoder_tab_restore_shift_{}", std::process::id()));
        let project_a = root.join("a");
        let project_c = root.join("c");
        let missing = root.join("gone");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&project_a).unwrap();
        std::fs::create_dir_all(&project_c).unwrap();
        let a1 = project_a.join("a1.txt");
        let c1 = project_c.join("c1.txt");
        std::fs::write(&a1, "x\n").unwrap();
        std::fs::write(&c1, "x\n").unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));

        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new_sources_with_active(
                vec![
                    ProjectSource::local(project_a.clone()),
                    ProjectSource::local(missing.clone()),
                    ProjectSource::local(project_c.clone()),
                ],
                2, // アクティブは c（source 基準）
                Theme::dark(),
                None,
                cx,
            )
        });
        workspace.update_in(cx, |workspace, window, cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
            assert_eq!(
                workspace.project_sessions.projects.len(),
                2,
                "消えたプロジェクトは飛ばされる"
            );
            assert_eq!(
                workspace.project_sessions.active, 1,
                "アクティブも詰めた並びへ写す"
            );
            workspace.restore_open_file(
                &[
                    RestoredTabs::single(a1.clone()),
                    RestoredTabs::single(missing.join("gone.txt")),
                    RestoredTabs::single(c1.clone()),
                ],
                window,
                cx,
            );
            assert_eq!(
                workspace.project_sessions.projects[1].open_files,
                vec![c1.clone()],
                "c のタブ列が別プロジェクトのものにすり替わっている"
            );
        });
        let _ = std::fs::remove_dir_all(&root);
    }

    /// レールにフォーカスがある間は素の ↑/↓ がプロジェクト切替になり、**切り替えてもフォーカスは
    /// レールに残る**＝連打できる。Escape で作業面へ抜け、⌘{ ⌘} は常にタブ切替のまま（2026-09-12）。
    #[gpui::test]
    fn rail_focus_routes_arrow_keys_to_projects(cx: &mut gpui::TestAppContext) {
        fn key(stroke: &str) -> KeyDownEvent {
            KeyDownEvent {
                keystroke: gpui::Keystroke::parse(stroke).unwrap(),
                is_held: false,
                prefer_character_input: false,
            }
        }

        let root =
            std::env::temp_dir().join(format!("necoder_rail_arrow_switch_{}", std::process::id()));
        let project_a = root.join("a");
        let project_b = root.join("b");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&project_a).unwrap();
        std::fs::create_dir_all(&project_b).unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));

        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new(
                vec![project_a.clone(), project_b.clone()],
                Theme::dark(),
                None,
                cx,
            )
        });
        workspace.update_in(cx, |workspace, window, cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
            assert_eq!(workspace.project_sessions.active, 0);

            // レールを押した状態＝レールにフォーカスがある状態を作る。
            let rail = workspace.chrome.rail_focus.clone();
            window.focus(&rail, cx);

            workspace.on_rail_key_down(&key("down"), window, cx);
            assert_eq!(
                workspace.project_sessions.active, 1,
                "↓ で次のプロジェクトへ"
            );
            assert!(
                workspace.chrome.rail_focus.is_focused(window),
                "切替後もフォーカスがレールに残らないと 2 回目の ↑↓ が効かない"
            );

            workspace.on_rail_key_down(&key("down"), window, cx);
            assert_eq!(workspace.project_sessions.active, 0, "末尾からは先頭へ回る");
            workspace.on_rail_key_down(&key("up"), window, cx);
            assert_eq!(
                workspace.project_sessions.active, 1,
                "↑ で前のプロジェクトへ（循環）"
            );

            // 修飾キー付きは横取りしない（⌃⌘↑↓ は keymap 側で受ける）。
            workspace.on_rail_key_down(&key("ctrl-cmd-down"), window, cx);
            assert_eq!(
                workspace.project_sessions.active, 1,
                "修飾キー付きはここで処理しない"
            );

            // ⌘{ ⌘} はレールにフォーカスがあってもタブ切替のまま（付け替えは廃止）。
            workspace.select_next_tab(&SelectNextTab, window, cx);
            workspace.select_prev_tab(&SelectPrevTab, window, cx);
            assert_eq!(
                workspace.project_sessions.active, 1,
                "⌘{{ ⌘}} はプロジェクトを動かさない"
            );

            // Escape で作業面へ戻る＝以後 ↑/↓ はレールに届かない。
            workspace.on_rail_key_down(&key("escape"), window, cx);
            assert!(
                !workspace.chrome.rail_focus.is_focused(window),
                "Escape でレールからフォーカスが外れる"
            );
        });
        let _ = std::fs::remove_dir_all(&root);
    }

    /// レールのキー操作（↑/↓・⌃⌘↑↓・⌘1..9）は**レールに出ている枠だけ**を数える。Captain や
    /// ＋ Task が作った Task worktree は slot の末尾に足されるがレールには出ないので、そこへは
    /// 入らない（2026-10-07 本人指摘: 移動が worktree の中まで含んでいた）。
    #[gpui::test]
    fn rail_keys_skip_task_worktrees(cx: &mut gpui::TestAppContext) {
        fn key(stroke: &str) -> KeyDownEvent {
            KeyDownEvent {
                keystroke: gpui::Keystroke::parse(stroke).unwrap(),
                is_held: false,
                prefer_character_input: false,
            }
        }

        let root = std::env::temp_dir().join(format!(
            "necoder_rail_skips_tasks_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        // slot の並び = a / b / a の Task 2 本 / c（Task を作った後に c を開いた並び）。
        // レールに出るのは a・b・c の 3 枠。
        let roots: Vec<PathBuf> = ["a", "b", "a-task-1", "a-task-2", "c"]
            .iter()
            .map(|name| root.join(name))
            .collect();
        for path in &roots {
            std::fs::create_dir_all(path).unwrap();
        }
        let settings_path = root.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"onboarded":true,"agent_prewarm":false}"#,
        )
        .unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));

        let (workspace, cx) = cx
            .add_window_view(|_window, cx| Workspace::new(roots.clone(), Theme::dark(), None, cx));
        workspace.update_in(cx, |workspace, window, cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
            for (index, repository) in ["repo-a", "repo-b", "repo-a", "repo-a", "repo-c"]
                .iter()
                .enumerate()
            {
                workspace.project_sessions.projects[index]
                    .task_space
                    .repository_id = repository.to_string();
            }
            for index in [2, 3] {
                workspace.project_sessions.projects[index].task_space.kind = SpaceKind::Task;
            }
            assert_eq!(workspace.rail_slots(), vec![0, 1, 4]);
            assert_eq!(workspace.project_sessions.active, 0);

            let rail = workspace.chrome.rail_focus.clone();
            window.focus(&rail, cx);
            workspace.on_rail_key_down(&key("down"), window, cx);
            assert_eq!(workspace.project_sessions.active, 1, "a → b");
            workspace.on_rail_key_down(&key("down"), window, cx);
            assert_eq!(
                workspace.project_sessions.active, 4,
                "b の次は c。間の Task worktree へは入らない"
            );
            workspace.on_rail_key_down(&key("down"), window, cx);
            assert_eq!(workspace.project_sessions.active, 0, "末尾から先頭へ回る");
            workspace.on_rail_key_down(&key("up"), window, cx);
            assert_eq!(workspace.project_sessions.active, 4, "↑ も Task を飛ばす");

            // ⌃⌘↑↓ も同じ巡り方。Task に居る時は、レールで点いている a の枠から数える。
            workspace.switch_project(2, window, cx);
            assert_eq!(workspace.project_sessions.active, 2);
            workspace.switch_adjacent_project(1, window, cx);
            assert_eq!(workspace.project_sessions.active, 1, "a の Task の次は b");
            workspace.switch_project(3, window, cx);
            workspace.switch_adjacent_project(-1, window, cx);
            assert_eq!(workspace.project_sessions.active, 4, "a の Task の前は c");

            // ⌘1..9 はレールの n 番目。⌘3 = c（slot の 3 番目の Task ではない）・⌘4 は枠が無い。
            workspace.switch_rail_project_flashed(0, window, cx);
            assert_eq!(workspace.project_sessions.active, 0);
            workspace.switch_rail_project_flashed(2, window, cx);
            assert_eq!(
                workspace.project_sessions.active, 4,
                "⌘3 はレール 3 枠目の c"
            );
            workspace.switch_rail_project_flashed(3, window, cx);
            assert_eq!(
                workspace.project_sessions.active, 4,
                "⌘4 はレールに 4 枠目が無いので動かない（Task へ行かない）"
            );
        });
        let _ = std::fs::remove_dir_all(&root);
    }

    /// レールで ↑/↓ を連打している最中に、**まだ開いていないプロジェクト**へ着地して
    /// タブ復元が走っても宛先はレールに残ること。復元は 1 枚ごとにエディタへフォーカスを
    /// 移すので、戻さないとその瞬間から ↑/↓ がキャレット移動になって連打が止まる
    /// （HTML タブが出た瞬間に止まる、という見え方・2026-09-19 本人報告）。
    #[gpui::test]
    fn restoring_a_projects_tabs_does_not_steal_the_rails_keys(cx: &mut gpui::TestAppContext) {
        fn key(stroke: &str) -> KeyDownEvent {
            KeyDownEvent {
                keystroke: gpui::Keystroke::parse(stroke).unwrap(),
                is_held: false,
                prefer_character_input: false,
            }
        }

        let root =
            std::env::temp_dir().join(format!("necoder_rail_restore_focus_{}", std::process::id()));
        let project_a = root.join("a");
        let project_b = root.join("b");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&project_a).unwrap();
        std::fs::create_dir_all(&project_b).unwrap();
        let page = project_b.join("index.html");
        std::fs::write(&page, "<h1>hi</h1>\n").unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));
        ::webview_view::disable_native_webviews_for_tests();

        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new(
                vec![project_a.clone(), project_b.clone()],
                Theme::dark(),
                None,
                cx,
            )
        });
        workspace.update_in(cx, |workspace, window, cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
            // b は「まだ開いていない・HTML タブが 1 枚ある」状態にする（= 着地で復元が走る）。
            workspace.project_sessions.projects[1].open_files = vec![page.clone()];
            workspace.project_sessions.projects[1].active_file = 0;
            workspace.project_sessions.sessions[1].loaded = false;

            let rail = workspace.chrome.rail_focus.clone();
            window.focus(&rail, cx);
            workspace.on_rail_key_down(&key("down"), window, cx);
            assert_eq!(workspace.project_sessions.active, 1, "↓ で b へ");
            assert_eq!(workspace.tabs.len(), 1, "b のタブが復元される");
            assert!(
                workspace.chrome.rail_focus.is_focused(window),
                "タブ復元がレールからキーの宛先を奪っている（↑/↓ の連打が止まる）"
            );

            // 連打が続くこと（止まっていたらここで active が動かない）。
            workspace.on_rail_key_down(&key("down"), window, cx);
            assert_eq!(workspace.project_sessions.active, 0, "復元後も ↑/↓ が効く");

            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        let _ = std::fs::remove_dir_all(&root);
    }

    /// AI 全画面中でも、エディタ領域を前に出す操作（設定を開く・ファイルを開く）は通ること。
    /// 全画面は中央を Agent に差し替えるので、畳まないと「開いたのに何も起きない」になる。
    #[gpui::test]
    fn opening_a_surface_while_the_agent_is_maximized_unmaximizes_it(
        cx: &mut gpui::TestAppContext,
    ) {
        let root =
            std::env::temp_dir().join(format!("necoder_agent_unmaximize_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("a.txt");
        std::fs::write(&file, "x\n").unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));

        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new(vec![root.clone()], Theme::dark(), None, cx)
        });
        workspace.update_in(cx, |workspace, window, cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }

            // ⌘, で設定を開く。
            workspace.toggle_agent_full_screen_state(window, cx);
            assert!(workspace.chrome.agent_full_screen);
            workspace.open_settings_action(&OpenSettings, window, cx);
            assert!(workspace.chrome.show_settings);
            assert!(
                !workspace.chrome.agent_full_screen,
                "設定を開いたら全画面は畳む（中央が Agent のままでは設定が見えない）"
            );
            assert!(workspace.chrome.show_right, "抜けた先でも AI は消えない");

            // ファイルを開く経路（⌘P・ツリー・検索ジャンプ）。
            workspace.toggle_agent_full_screen_state(window, cx);
            assert!(workspace.chrome.agent_full_screen);
            workspace.open_file(file.clone(), window, cx);
            assert!(
                !workspace.chrome.agent_full_screen,
                "ファイルを開いたら全画面は畳む"
            );

            // transcript のリンク（2026-11-12 報告: 全画面のまま押しても何も見えなかった）。
            workspace.toggle_agent_full_screen_state(window, cx);
            assert!(workspace.chrome.agent_full_screen);
            let active = workspace.project_sessions.active;
            workspace.open_transcript_path(active, file.clone(), Some(1), None, cx);
            assert!(
                !workspace.chrome.agent_full_screen,
                "transcript のリンクを押したら全画面は畳む"
            );
        });
        let _ = std::fs::remove_dir_all(&root);
    }

    /// ターミナルの置き場所（下 ↔ 右）をパレットから切り替える: settings.json に書き、閉じていれば開いて
    /// 見せる。右でも下でも、エディタと AI 全画面の両方の画面を描ける。
    #[gpui::test]
    fn terminal_position_switches_between_bottom_and_right(cx: &mut gpui::TestAppContext) {
        let root =
            std::env::temp_dir().join(format!("necoder_terminal_position_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true,"agent_prewarm":false}"#).unwrap();
        cx.update(|cx| settings::init(Some(settings_path.clone()), None, cx));
        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new(vec![root.clone()], Theme::dark(), None, cx)
        });
        workspace.update_in(cx, |workspace, window, cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
            // 本物のシェル（PTY の読み手のスレッド）を起こさない端末を先に置く（開いた時に使われる）。
            let dock = workspace.project_sessions.sessions[0].terminal_dock.clone();
            dock.update(cx, |dock, cx| dock.ensure_active_test(cx));
            assert!(!terminal_on_right(cx), "既定は下");
            assert!(!workspace.chrome.show_bottom);
            workspace.toggle_terminal_position(&ToggleTerminalPosition, window, cx);
            assert!(terminal_on_right(cx), "右へ");
            assert!(workspace.chrome.show_bottom, "閉じていたら開いて見せる");
        });
        let written = std::fs::read_to_string(&settings_path).unwrap();
        assert!(
            written.contains(r#""terminal_position": "right""#),
            "settings.json に書く: {written}"
        );
        for full_screen in [false, true] {
            workspace.update_in(cx, |workspace, window, cx| {
                if workspace.chrome.agent_full_screen != full_screen {
                    workspace.toggle_agent_full_screen_state(window, cx);
                }
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
        }
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.toggle_terminal_position(&ToggleTerminalPosition, window, cx);
            assert!(!terminal_on_right(cx), "下へ戻す");
            assert!(workspace.chrome.show_bottom);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        let _ = std::fs::remove_dir_all(&root);
    }

    #[gpui::test]
    fn agent_full_screen_keeps_thread_tab_keys(cx: &mut gpui::TestAppContext) {
        let root = std::env::temp_dir().join(format!(
            "necoder_agent_fullscreen_keys_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).unwrap();
        cx.update(|cx| {
            settings::init(Some(settings_path), None, cx);
            let bindings = keymap_core::load_bindings(keymap_core::DEFAULT_KEYMAP_JSON, cx)
                .expect("既定 keymap がロードできる");
            cx.bind_keys(bindings);
        });

        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new(vec![root.clone()], Theme::dark(), None, cx)
        });
        workspace.update_in(cx, |workspace, window, cx| {
            // notify watcher の実スレッドが test scheduler の task を起こすと「非決定的」判定で
            // panic するため、キー配送の検証に不要な watcher は最初に落とす。
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
            workspace
                .agent_panel
                .update(cx, |panel, cx| panel.new_thread(cx));
            workspace.toggle_agent_full_screen_state(window, cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();

        let before = workspace.read_with(cx, |workspace, cx| {
            workspace.agent_panel.read(cx).statuses().len()
        });
        assert_eq!(before, 2, "スレッドが2枚ある前提");

        // 全画面中に左ドック（エクスプローラ等）を触ると agent_active が false になる。
        // その後でも ⌘W はスレッドタブに効かなければならない（実バグの再現条件）。
        workspace.update_in(cx, |workspace, _window, _cx| {
            workspace.agent_active = false;
        });
        cx.simulate_keystrokes("cmd-w");
        let after = workspace.read_with(cx, |workspace, cx| {
            workspace.agent_panel.read(cx).statuses().len()
        });
        assert_eq!(after, 1, "AI 全画面でも ⌘W はスレッドタブを閉じる");

        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        let _ = std::fs::remove_dir_all(root);
    }

    /// Agent タブの入力欄で ⌘T = 新しいスレッド（⌘W で閉じるのと対）。入力欄は Editor なので、
    /// エディタの ⌘T（ワークスペースのシンボル検索）に取られないことを実際のキー配送で確かめる。
    #[gpui::test]
    fn cmd_t_in_the_agent_composer_opens_a_new_thread(cx: &mut gpui::TestAppContext) {
        let root = std::env::temp_dir().join(format!("necoder_agent_cmd_t_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"onboarded":true,"agent_prewarm":false}"#,
        )
        .unwrap();
        cx.update(|cx| {
            settings::init(Some(settings_path), None, cx);
            let bindings = keymap_core::load_bindings(keymap_core::DEFAULT_KEYMAP_JSON, cx)
                .expect("既定 keymap がロードできる");
            cx.bind_keys(bindings);
        });
        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new(vec![root.clone()], Theme::dark(), None, cx)
        });
        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
            workspace.chrome.show_right = true;
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        workspace.update_in(cx, |workspace, window, cx| {
            workspace
                .agent_panel
                .update(cx, |panel, cx| panel.focus_composer(window, cx));
        });
        cx.run_until_parked();
        let threads = |workspace: &Entity<Workspace>, cx: &mut gpui::VisualTestContext| {
            workspace.read_with(cx, |workspace, cx| {
                workspace.agent_panel.read(cx).statuses().len()
            })
        };
        let before = threads(&workspace, cx);

        cx.simulate_keystrokes("cmd-t");
        assert_eq!(
            threads(&workspace, cx),
            before + 1,
            "入力欄の ⌘T で新しいスレッドが開く"
        );
        assert!(
            workspace.read_with(cx, |workspace, _| workspace.overlays.picker.is_none()),
            "シンボル検索のピッカーは開かない"
        );

        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        let _ = std::fs::remove_dir_all(root);
    }

    /// 端末のキー配送の検証用: 既定 keymap（`platform` 版）を張り、下ドックの端末 1 枚に
    /// フォーカスした窓。端末は PTY を起動しない（書いたバイト列を記録する）。
    fn terminal_key_fixture(
        cx: &mut gpui::TestAppContext,
        platform: keymap_core::KeymapPlatform,
    ) -> (
        Entity<Workspace>,
        Entity<terminal_view::TerminalView>,
        &mut gpui::VisualTestContext,
        PathBuf,
    ) {
        let root = std::env::temp_dir().join(format!(
            "necoder_terminal_keys_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"onboarded":true,"agent_prewarm":false}"#,
        )
        .unwrap();
        cx.update(|cx| {
            settings::init(Some(settings_path), None, cx);
            let bindings =
                keymap_core::load_bindings(&keymap_core::default_keymap_json(platform), cx)
                    .expect("既定 keymap がロードできる");
            cx.bind_keys(bindings);
        });
        let (workspace, cx) =
            cx.add_window_view(|_, cx| Workspace::new(vec![root.clone()], Theme::dark(), None, cx));
        let terminal = workspace.update_in(cx, |workspace, window, cx| {
            for session in &mut workspace.project_sessions.sessions {
                session._watch = None;
                session._watch_pump = None;
            }
            workspace.chrome.show_bottom = true;
            let dock = workspace.project_sessions.sessions[0].terminal_dock.clone();
            let terminal = dock.update(cx, |dock, cx| dock.ensure_active_test(cx));
            window.focus(&terminal.read(cx).focus_handle(), cx);
            terminal
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        (workspace, terminal, cx, root)
    }

    /// 端末にフォーカスがある時の ⌘F は端末内の検索（全域のバッファ内検索に取られない）。
    /// gpui は context の無い束縛を一番深いコンテキストと同じ深さに置くので、keymap の
    /// `Terminal` セクションが全域より後ろに無いと負ける（2026-09-26 まで負けていた）。
    #[gpui::test]
    fn terminal_keys_win_over_global_bindings(cx: &mut gpui::TestAppContext) {
        let (workspace, terminal, cx, root) =
            terminal_key_fixture(cx, keymap_core::KeymapPlatform::MacOs);
        cx.simulate_keystrokes("cmd-f");
        assert!(
            terminal.read_with(cx, |terminal, _| terminal.search_open()),
            "⌘F で端末内検索が開く"
        );
        assert!(
            workspace.read_with(cx, |workspace, _| workspace.buffer_search.is_none()),
            "全域のバッファ内検索に取られない"
        );
        // 検索欄に打った文字は PTY へ流れない。Esc で閉じると端末へ戻る。
        cx.simulate_keystrokes("a b enter escape");
        assert!(!terminal.read_with(cx, |terminal, _| terminal.search_open()));
        assert!(terminal.read_with(cx, |terminal, _| terminal.debug_written_input().is_empty()));
        cx.simulate_keystrokes("enter");
        assert_eq!(
            terminal.read_with(cx, |terminal, _| terminal.debug_written_input()),
            b"\r"
        );
        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        let _ = std::fs::remove_dir_all(root);
    }

    /// 端末の ⌘F バーの入力欄（IME の正しい EditorView・`Editor` は `Terminal` より深い）の中でも、
    /// 端末の束は端末の物: ⌘F は全域のバッファ内検索に取られず、⌘W は裏のエディタのタブではなく
    /// 端末を閉じる（R12）。
    #[gpui::test]
    fn terminal_keys_win_inside_the_search_field(cx: &mut gpui::TestAppContext) {
        let (workspace, terminal, cx, root) =
            terminal_key_fixture(cx, keymap_core::KeymapPlatform::MacOs);
        // 裏にエディタのタブ（全域の ⌘F / ⌘W が効く相手）を開いてから端末へ戻る。
        let notes = root.join("notes.txt");
        std::fs::write(&notes, "hello\n").unwrap();
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_file_sync(notes.clone(), window, cx);
            window.focus(&terminal.read(cx).focus_handle(), cx);
        });
        cx.simulate_keystrokes("cmd-f");
        cx.simulate_input("ab");
        cx.simulate_keystrokes("cmd-f");
        assert!(terminal.read_with(cx, |terminal, _| terminal.search_open()));
        assert!(
            workspace.read_with(cx, |workspace, _| workspace.buffer_search.is_none()),
            "検索欄の中でも全域のバッファ内検索に取られない"
        );
        cx.simulate_keystrokes("cmd-w");
        let (tabs, terminal_tabs) = workspace.read_with(cx, |workspace, cx| {
            (
                workspace.tabs.len(),
                workspace.project_sessions.sessions[0]
                    .terminal_dock
                    .read(cx)
                    .debug_tabs()
                    .0,
            )
        });
        assert_eq!(tabs, 1, "裏のエディタのタブは閉じない");
        assert_eq!(terminal_tabs, 0, "⌘W は端末を閉じる");
        assert!(terminal.read_with(cx, |terminal, _| terminal.debug_written_input().is_empty()));
        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        if let Err(error) = std::fs::remove_dir_all(&root) {
            eprintln!("一時ディレクトリを消せない（{}）: {error}", root.display());
        }
    }

    /// Windows / Linux では ⌃ + 文字がシェルへ届く（全域の Ctrl+F / Ctrl+W / Ctrl+P / Ctrl+J に
    /// 取られない）。端末の操作は Ctrl+Shift + 文字。
    #[gpui::test]
    fn control_keys_reach_the_shell_with_the_windows_keymap(cx: &mut gpui::TestAppContext) {
        let (workspace, terminal, cx, root) =
            terminal_key_fixture(cx, keymap_core::KeymapPlatform::Windows);
        cx.simulate_keystrokes("ctrl-f ctrl-w ctrl-p ctrl-j ctrl-k");
        assert_eq!(
            terminal.read_with(cx, |terminal, _| terminal.debug_written_input()),
            [0x06, 0x17, 0x10, 0x0a, 0x0b],
            "⌃F ⌃W ⌃P ⌃J ⌃K がそのまま届く"
        );
        assert!(workspace.read_with(cx, |workspace, _| workspace.buffer_search.is_none()));
        cx.simulate_keystrokes("ctrl-shift-f");
        assert!(terminal.read_with(cx, |terminal, _| terminal.search_open()));
        let _ = std::fs::remove_dir_all(root);
    }

    /// ⌘Z はエクスプローラにフォーカスがある時だけファイル操作を 1 手戻し、エディタにある時は
    /// 従来どおりエディタの undo（H30）。名前の変更 → 取り消し・作成 → 取り消しを一時ディレクトリで。
    #[gpui::test]
    fn explorer_cmd_z_undoes_file_operations_only_with_explorer_focus(
        cx: &mut gpui::TestAppContext,
    ) {
        let root =
            std::env::temp_dir().join(format!("necoder_explorer_undo_keys_{}", std::process::id()));
        if root.exists() {
            std::fs::remove_dir_all(&root).expect("前回の一時ディレクトリを消す");
        }
        let project = root.join("project");
        std::fs::create_dir_all(&project).expect("一時プロジェクト");
        std::fs::write(project.join("a.txt"), "a\n").expect("a.txt");
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).expect("settings");
        cx.update(|cx| {
            settings::init(Some(settings_path), None, cx);
            let bindings = keymap_core::load_bindings(keymap_core::DEFAULT_KEYMAP_JSON, cx)
                .expect("既定 keymap がロードできる");
            cx.bind_keys(bindings);
        });
        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new(vec![project.clone()], Theme::dark(), None, cx)
        });
        let draw = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
            cx.run_until_parked();
        };
        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        draw(cx);

        // 名前の変更（インライン命名の確定まで本物の経路）: a.txt → b.txt。
        let name_it = |workspace: &Entity<Workspace>,
                       kind: NamingKind,
                       base: PathBuf,
                       is_dir: bool,
                       name: &'static str,
                       cx: &mut gpui::VisualTestContext| {
            workspace.update_in(cx, |workspace, window, cx| {
                workspace.start_naming(kind, base, is_dir, window, cx);
                workspace.explorer.update(cx, |explorer, cx| {
                    explorer.update_naming(|naming| naming.value = name.to_string(), cx)
                });
                workspace.confirm_naming(window, cx);
            });
        };
        let canonical_root = workspace.read_with(cx, |workspace, _cx| {
            workspace
                .active_worktree()
                .map(|worktree| worktree.root().to_path_buf())
                .expect("プロジェクトが開いている")
        });
        name_it(
            &workspace,
            NamingKind::Rename,
            canonical_root.join("a.txt"),
            false,
            "b.txt",
            cx,
        );
        draw(cx);
        assert!(project.join("b.txt").exists() && !project.join("a.txt").exists());
        cx.simulate_keystrokes("cmd-z");
        assert!(
            project.join("a.txt").exists() && !project.join("b.txt").exists(),
            "エクスプローラにフォーカスがある ⌘Z は名前の変更を戻す"
        );

        // 新規ファイル → エディタで開く（フォーカスはエディタ）。
        name_it(
            &workspace,
            NamingKind::NewFile,
            canonical_root.clone(),
            true,
            "c.txt",
            cx,
        );
        draw(cx);
        assert!(project.join("c.txt").exists());
        cx.simulate_keystrokes("cmd-z");
        assert!(
            project.join("c.txt").exists(),
            "エディタにフォーカスがある ⌘Z はエディタの undo（ファイルは消さない）"
        );
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.focus_explorer(window, cx);
        });
        draw(cx);
        cx.simulate_keystrokes("cmd-z");
        assert!(
            !project.join("c.txt").exists(),
            "エクスプローラへ戻ると ⌘Z は作成を取り消す"
        );

        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        std::fs::remove_dir_all(&root).expect("後片付け");
    }

    /// エクスプローラの空きを押すとフォーカスがエクスプローラへ移る（⌘Z の宛先・H30）。
    /// ファイル行を押した時はエディタへ渡し、エクスプローラが取り返さない。
    #[gpui::test]
    fn explorer_clicks_take_focus_but_file_rows_hand_it_to_the_editor(
        cx: &mut gpui::TestAppContext,
    ) {
        let root =
            std::env::temp_dir().join(format!("necoder_explorer_focus_{}", std::process::id()));
        if root.exists() {
            std::fs::remove_dir_all(&root).expect("前回の一時ディレクトリを消す");
        }
        let project = root.join("project");
        std::fs::create_dir_all(&project).expect("一時プロジェクト");
        std::fs::write(project.join("a.txt"), "a\n").expect("a.txt");
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).expect("settings");
        cx.update(|cx| settings::init(Some(settings_path), None, cx));
        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new(vec![project.clone()], Theme::dark(), None, cx)
        });
        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        // ツリーの 1 行目（a.txt）= タイトルバー + エクスプローラの見出しの下。
        let row = point(
            px(RAIL_WIDTH + 60.),
            px(TITLEBAR_HEIGHT + 28. + ROW_HEIGHT / 2. + 2.),
        );
        let empty = point(px(RAIL_WIDTH + 60.), px(TITLEBAR_HEIGHT + 300.));
        // (エクスプローラにフォーカス, エディタにフォーカス)
        let focus_state = |cx: &mut gpui::VisualTestContext| {
            workspace.update_in(cx, |workspace, window, cx| {
                let editor = workspace
                    .active_editor()
                    .is_some_and(|editor| editor.read(cx).focus_handle(cx).is_focused(window));
                (workspace.chrome.explorer_focus.is_focused(window), editor)
            })
        };
        cx.simulate_click(empty, gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            focus_state(cx),
            (true, false),
            "エクスプローラの空きを押すとフォーカスが移る"
        );

        cx.simulate_click(row, gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            focus_state(cx),
            (false, true),
            "ファイル行を押すとエディタへ渡る"
        );

        // 開いているファイルの行（タブへ切り替えるだけ・同期でエディタへ）も同じ。
        cx.simulate_click(empty, gpui::Modifiers::none());
        cx.simulate_click(row, gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            focus_state(cx),
            (false, true),
            "開いているファイルの行でもエディタへ渡る"
        );

        // Escape: 開いている右クリックメニューを先に閉じ、次でエディタへ戻る。
        cx.simulate_click(empty, gpui::Modifiers::none());
        let menu_target = project.join("a.txt");
        workspace.update_in(cx, |workspace, _window, cx| {
            workspace.show_context_menu(menu_target, false, empty, cx)
        });
        cx.simulate_keystrokes("escape");
        let menu_open = workspace.read_with(cx, |workspace, cx| {
            workspace.explorer_context_menu(cx).is_some()
        });
        assert!(!menu_open, "Escape はまずメニューを閉じる");
        assert_eq!(
            focus_state(cx),
            (true, false),
            "フォーカスはエクスプローラのまま"
        );
        cx.simulate_keystrokes("escape");
        assert_eq!(
            focus_state(cx),
            (false, true),
            "次の Escape でエディタへ戻る"
        );

        std::fs::remove_dir_all(&root).expect("後片付け");
    }

    /// ⌘P（D19）: 最近開いたファイルが上に来る。gitignore で隠れたファイルは 1 回目には出ず、
    /// 一致なしの時だけ出る「無視されたファイルも探す」（2 回目）で、Picker を開いたまま足される。
    #[gpui::test]
    fn file_finder_ranks_recent_files_and_finds_ignored_files_on_the_second_pass(
        cx: &mut gpui::TestAppContext,
    ) {
        let root =
            std::env::temp_dir().join(format!("necoder_finder_passes_{}", std::process::id()));
        if root.exists() {
            std::fs::remove_dir_all(&root).expect("前回の一時ディレクトリを消す");
        }
        let project = root.join("project");
        std::fs::create_dir_all(project.join("src")).expect("src");
        std::fs::create_dir_all(project.join("build")).expect("build");
        for name in ["src/a.txt", "src/b.txt", "src/zzz.txt"] {
            std::fs::write(project.join(name), "x\n").expect("ファイル");
        }
        std::fs::write(project.join(".gitignore"), ".env\nbuild/\n").expect(".gitignore");
        std::fs::write(project.join(".env"), "SECRET=1\n").expect(".env");
        std::fs::write(project.join("build/out.js"), "x\n").expect("build/out.js");
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).expect("settings");
        cx.update(|cx| settings::init(Some(settings_path), None, cx));
        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new(vec![project.clone()], Theme::dark(), None, cx)
        });
        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        let canonical_root = workspace.read_with(cx, |workspace, _cx| {
            workspace
                .active_worktree()
                .map(|worktree| worktree.root().to_path_buf())
                .expect("プロジェクトが開いている")
        });
        // 名前順では最後の zzz.txt を開いておく（最近開いたファイル）。LSP の無い拡張子にして、
        // 言語サーバの起動（別スレッド）でテストのスケジューラを乱さない。
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_file(canonical_root.join("src/zzz.txt"), window, cx);
        });
        cx.run_until_parked();
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_file_finder(&FileFinder, window, cx);
        });
        cx.run_until_parked();

        let (picker, first) = workspace.read_with(cx, |workspace, cx| {
            let picker = workspace.overlays.picker.clone().expect("⌘P が開いている");
            let first = picker
                .read(cx)
                .matched_ids()
                .first()
                .and_then(|id| workspace.overlays.picker_files.get(*id).cloned());
            let listed_ignored = workspace
                .overlays
                .picker_files
                .iter()
                .any(|path| path.ends_with(".env") || path.ends_with("build/out.js"));
            assert!(!listed_ignored, "1 回目に無視されたファイルは出ない");
            (picker, first)
        });
        assert_eq!(
            first,
            Some(canonical_root.join("src/zzz.txt")),
            "最近開いたファイルが先頭"
        );

        picker.update(cx, |picker, cx| picker.set_query(".env", cx));
        assert!(
            picker.read_with(cx, |picker, _cx| picker.matched_ids().is_empty()
                && picker.fallback_visible()),
            "1 回目で見つからない時だけ「無視されたファイルも探す」が出る"
        );
        picker.update(cx, |picker, cx| picker.confirm_selected(cx));
        cx.run_until_parked();
        let found = workspace.read_with(cx, |workspace, cx| {
            assert!(
                workspace.overlays.picker.is_some(),
                "2 回目を探しても Picker は開いたまま"
            );
            picker
                .read(cx)
                .matched_ids()
                .first()
                .and_then(|id| workspace.overlays.picker_files.get(*id).cloned())
        });
        assert_eq!(found, Some(canonical_root.join(".env")), "2 回目で見つかる");

        std::fs::remove_dir_all(&root).expect("後片付け");
    }

    /// F0.5 入口: titlebar の `Editor | Fleet` セグメントが ⌘⇧M と同じ 1 本の道（`ToggleFleet`）で
    /// 面を切り替え、**Editor に居る間も**要対応の件数が数えられる（バッジの素）こと。
    #[gpui::test]
    fn mode_switch_and_attention_badge_share_one_seam(cx: &mut gpui::TestAppContext) {
        let root = std::env::temp_dir().join(format!(
            "necoder_mode_switch_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"onboarded":true,"agent_prewarm":false}"#,
        )
        .unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));
        let (workspace, cx) =
            cx.add_window_view(|_, cx| Workspace::new(vec![root.clone()], Theme::dark(), None, cx));
        workspace.update_in(cx, |workspace, window, cx| {
            for session in &mut workspace.project_sessions.sessions {
                session._watch = None;
                session._watch_pump = None;
            }
            // 静穏（要対応 0）ではバッジを出さない＝件数が 0。
            assert!(!workspace.chrome.fleet_mode);
            assert_eq!(workspace.attention_badge_count(cx), 0);

            // Failed な Task は Editor に居ても数に入る（「裁くべきものが目に入る」の素）。
            // IntegrationSpace は対象外なので、Task 扱いにしてから phase を倒す。
            workspace.project_sessions.projects[0].task_space.kind = SpaceKind::Task;
            workspace.project_sessions.projects[0].task_space.phase = TaskPhase::Failed;
            assert_eq!(workspace.attention_badge_count(cx), 1);

            // セグメントのクリックもキー（⌘⇧M）もこの 1 本を通る。
            workspace.toggle_fleet_mode(&ToggleFleet, window, cx);
            assert!(workspace.chrome.fleet_mode, "Fleet に入る");
            workspace.toggle_fleet_mode(&ToggleFleet, window, cx);
            assert!(!workspace.chrome.fleet_mode, "Editor に戻る");
        });
    }

    /// レールの「AI スレッド一覧」: Editor では左カラムを herd に切り替え、Todo / git とは排他、押し直すと
    /// エクスプローラへ戻る。Fleet 中は同じアイコンが Fleet サイドバーへの帰り道になる。
    #[gpui::test]
    fn the_rail_threads_icon_switches_the_left_column(cx: &mut gpui::TestAppContext) {
        let root = std::env::temp_dir().join(format!(
            "necoder_rail_threads_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"onboarded":true,"agent_prewarm":false}"#,
        )
        .unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));
        let (workspace, cx) =
            cx.add_window_view(|_, cx| Workspace::new(vec![root.clone()], Theme::dark(), None, cx));
        workspace.update_in(cx, |workspace, window, cx| {
            for session in &mut workspace.project_sessions.sessions {
                session._watch = None;
                session._watch_pump = None;
            }
            assert!(!workspace.herd_column_visible(cx));

            // Todo が出ていても一覧が取って代わる（左カラムは排他）。
            workspace
                .todo_panel
                .update(cx, |panel, cx| panel.set_open(true, cx));
            workspace.toggle_herd_sidebar(cx);
            assert!(workspace.herd_column_visible(cx));
            assert!(!workspace.todo_panel.read(cx).open, "Todo は畳む");

            // 押し直すとエクスプローラ（左カラムは開いたまま）。
            workspace.toggle_herd_sidebar(cx);
            assert!(!workspace.herd_column_visible(cx));
            assert!(workspace.chrome.show_left && !workspace.chrome.show_herd);

            // Fleet の既定は Fleet サイドバー。エクスプローラへ切り替えた後も同じアイコンで戻れる。
            workspace.toggle_fleet_mode(&ToggleFleet, window, cx);
            assert!(workspace.herd_column_visible(cx));
            workspace.toggle_herd_sidebar(cx);
            assert!(!workspace.herd_column_visible(cx), "エクスプローラへ");
            workspace.toggle_herd_sidebar(cx);
            assert!(workspace.herd_column_visible(cx), "Fleet サイドバーへ戻る");
        });
        let _ = std::fs::remove_dir_all(root);
    }

    /// Chat のテスト用の窓。チャットの置き場は一時ディレクトリへ向ける（実ユーザーの書類を触らない）。
    fn chat_workspace<'a>(
        cx: &'a mut gpui::TestAppContext,
        label: &str,
    ) -> (
        PathBuf,
        gpui::Entity<Workspace>,
        &'a mut gpui::VisualTestContext,
    ) {
        let root = std::env::temp_dir().join(format!(
            "necoder_chat_mode_{label}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join("project")).unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(
            &settings_path,
            serde_json::json!({
                "onboarded": true,
                "agent_prewarm": false,
                "chat": { "directory": root.join("chats") },
            })
            .to_string(),
        )
        .unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));
        ::webview_view::disable_native_webviews_for_tests();
        let project = root.join("project");
        let (workspace, cx) =
            cx.add_window_view(|_, cx| Workspace::new(vec![project], Theme::dark(), None, cx));
        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in &mut workspace.project_sessions.sessions {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        (root, workspace, cx)
    }

    #[gpui::test]
    fn external_folder_open_switches_without_waiting_for_render(cx: &mut gpui::TestAppContext) {
        let (root, workspace, cx) = chat_workspace(cx, "external_folder");
        let folder = root.join("another folder 日本語");
        std::fs::create_dir_all(&folder).unwrap();
        let folder = paths::canonicalize_or_keep(folder);
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.set_chat_mode(true, window, cx);
            workspace.open_external_paths(vec![folder.clone()], window, cx);
            assert!(!workspace.chat_mode());
            assert_eq!(workspace.active_slot().unwrap().worktree.root(), folder);
            assert!(workspace.overlays.pending_project_switch.is_none());
            // 既に開いているフォルダーでも Chat から戻る。
            workspace.set_chat_mode(true, window, cx);
            workspace.open_external_paths(vec![folder.clone()], window, cx);
            assert!(!workspace.chat_mode());
            assert_eq!(workspace.active_slot().unwrap().worktree.root(), folder);
            assert_eq!(workspace.project_sessions.projects.len(), 2);
        });
        let _ = std::fs::remove_dir_all(root);
    }

    /// 3 つのモードは排他で、Chat は開くまで何も作らない。Chat 中は枠（プロジェクト）が無く、
    /// 額縁は無彩色になる。
    #[gpui::test]
    fn chat_is_a_third_exclusive_mode_with_no_project(cx: &mut gpui::TestAppContext) {
        let (root, workspace, cx) = chat_workspace(cx, "exclusive");
        workspace.update_in(cx, |workspace, window, cx| {
            assert!(
                workspace.project_sessions.chat.is_none(),
                "開くまで session を作らない"
            );
            let project_color = workspace.frame_accent();

            workspace.toggle_fleet_mode(&ToggleFleet, window, cx);
            workspace.set_chat_mode(true, window, cx);
            assert!(workspace.chat_mode());
            assert!(!workspace.chrome.fleet_mode, "Fleet とは排他");
            assert!(
                workspace.active_slot().is_none(),
                "Chat はプロジェクトに属さない"
            );
            assert_eq!(workspace.frame_accent().s, 0.0, "額縁は無彩色");
            assert!(
                workspace.agent_panel.read(cx).is_chat(),
                "アクティブな session が Chat を指す"
            );

            // Chat から Fleet を押したら Fleet へ行く（Editor に落ちない）。
            workspace.toggle_fleet_mode(&ToggleFleet, window, cx);
            assert!(!workspace.chat_mode() && workspace.chrome.fleet_mode);
            assert!(!workspace.agent_panel.read(cx).is_chat());
            assert_eq!(
                workspace.frame_accent(),
                project_color,
                "プロジェクトの色に戻る"
            );

            // AI 全画面は Chat では意味を持たない（会話は最初から中央に居る）。
            workspace.set_chat_mode(true, window, cx);
            workspace.toggle_agent_full_screen_state(window, cx);
            assert!(!workspace.chrome.agent_full_screen);

            // レールでプロジェクトを選んだら Chat を抜ける（同じプロジェクトでも「そこへ戻る」）。
            workspace.switch_project(0, window, cx);
            assert!(!workspace.chat_mode());
        });
        let _ = std::fs::remove_dir_all(root);
    }

    /// Chat の右で Editor のスレッドを開く（2026-11-12）。⌘W は右だけを閉じ、ファイルを開く操作は
    /// そのプロジェクトの Editor へ移ってから行う。Chat を抜けたら右は残らない。
    #[gpui::test]
    fn chat_peeks_an_editor_thread_and_hands_files_to_the_editor(cx: &mut gpui::TestAppContext) {
        let (root, workspace, cx) = chat_workspace(cx, "peek");
        let source = root.join("project/main.rs");
        std::fs::write(&source, "fn main() {}\n").unwrap();
        workspace.update_in(cx, |workspace, window, cx| {
            let project_panel = workspace.project_sessions.sessions[0].agent_panel.clone();
            workspace.set_chat_mode(true, window, cx);
            let chat_panel = workspace.agent_panel.clone();

            workspace.open_chat_peek(project_panel.clone(), 0, window, cx);
            assert_eq!(workspace.chrome.chat_peek.as_ref(), Some(&project_panel));
            assert!(workspace.chat_mode(), "Chat に居たまま");

            // ⌘W は右のスレッドだけを閉じる（チャットもスレッドも閉じない）。
            let chat_threads = chat_panel.read(cx).statuses().len();
            let project_threads = project_panel.read(cx).statuses().len();
            workspace.close_tab(&CloseTab, window, cx);
            assert!(workspace.chrome.chat_peek.is_none());
            assert_eq!(chat_panel.read(cx).statuses().len(), chat_threads);
            assert_eq!(project_panel.read(cx).statuses().len(), project_threads);

            // 右のスレッドのリンク → そのプロジェクトの Editor でファイルが開く。
            workspace.open_chat_peek(project_panel.clone(), 0, window, cx);
            workspace.on_panel_event(
                project_panel.clone(),
                &agent_panel::PanelEvent::OpenPathRequest {
                    path: source.clone(),
                    line: Some(1),
                    column: None,
                },
                cx,
            );
            assert!(
                workspace.chat_mode(),
                "移るのは window のある effect cycle で"
            );
            workspace.process_pending_shell_effects(window, cx);
            assert!(!workspace.chat_mode(), "Editor へ移った");
            assert_eq!(workspace.project_sessions.active, 0);
            assert!(workspace.chrome.chat_peek.is_none());
            assert!(
                workspace.chrome.show_right,
                "スレッドは右のドックに見えている"
            );
        });
        // 読み込みは背景（open_file_then）。
        cx.run_until_parked();
        workspace.update_in(cx, |workspace, window, cx| {
            assert!(
                workspace.tabs.iter().any(|tab| tab.path == source),
                "ファイルはプロジェクト側のタブに開いた"
            );
            // Chat へ戻ったら右は閉じている（前に開いていた物を勝手に出さない）。
            workspace.set_chat_mode(true, window, cx);
            assert!(workspace.chrome.chat_peek.is_none());
        });
        let _ = std::fs::remove_dir_all(root);
    }

    /// Chat のレールのスレッドのアイコンは押せる: Editor へ戻り、左にスレッド一覧が出る（2026-11-12）。
    #[gpui::test]
    fn the_threads_icon_in_chat_returns_to_the_editor_with_the_list(cx: &mut gpui::TestAppContext) {
        let (root, workspace, cx) = chat_workspace(cx, "threads_icon");
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.set_chat_mode(true, window, cx);
            workspace.show_threads_from_chat(window, cx);
            assert!(!workspace.chat_mode());
            assert!(workspace.herd_column_visible(cx));
            // もう一度押しても一覧は畳まない（トグルではない）。
            workspace.set_chat_mode(true, window, cx);
            workspace.show_threads_from_chat(window, cx);
            assert!(workspace.herd_column_visible(cx));
        });
        let _ = std::fs::remove_dir_all(root);
    }

    /// Chat で開いたタブは Chat の session のもの。プロジェクトの枠（復元されるタブの並び）を汚さない。
    #[gpui::test]
    fn chat_tabs_never_leak_into_the_project_slot(cx: &mut gpui::TestAppContext) {
        let (root, workspace, cx) = chat_workspace(cx, "slot");
        let source = root.join("project/main.rs");
        let artifact = root.join("chats/2026-09-18 timer/artifacts/timer.html");
        std::fs::write(&source, "fn main() {}\n").unwrap();
        std::fs::create_dir_all(artifact.parent().unwrap()).unwrap();
        std::fs::write(&artifact, "<p>timer</p>").unwrap();

        workspace.update_in(cx, |workspace, window, cx| {
            workspace.restore_open_file(&[RestoredTabs::single(source.clone())], window, cx);
            assert_eq!(workspace.tabs.len(), 1);

            workspace.set_chat_mode(true, window, cx);
            assert!(workspace.tabs.is_empty(), "Chat の右は最初は閉じている");
            workspace.pending_preview = Some(artifact.clone());
            workspace.process_pending_shell_effects(window, cx);
        });
        cx.run_until_parked();
        workspace.update_in(cx, |workspace, window, cx| {
            assert_eq!(workspace.tabs.len(), 1);
            assert_eq!(workspace.tabs[0].path, artifact);
            let editor = workspace.tabs[0].editor().cloned().expect("エディタのタブ");
            assert!(
                editor.read(cx).rendered_html(),
                "最初からプレビュー表示で開く"
            );
            assert!(
                editor.read(cx).html_preview_is_sandboxed(cx),
                "エージェントが書いた HTML は閉じ込めて見せる"
            );
            assert_eq!(
                workspace.project_sessions.projects[0].open_files,
                vec![source.clone()],
                "プロジェクトの枠に Chat のタブが混ざらない"
            );

            workspace.set_chat_mode(false, window, cx);
            assert_eq!(workspace.tabs.len(), 1);
            assert_eq!(
                workspace.tabs[0].path, source,
                "戻ればプロジェクトのタブがそのまま"
            );
        });
        let _ = std::fs::remove_dir_all(root);
    }

    /// 裏に回った session の HTML プレビューは隠す（OS の子ビューは GPUI の描画木から外れても残る）。
    #[gpui::test]
    fn the_hidden_sessions_preview_is_hidden_across_the_mode_switch(cx: &mut gpui::TestAppContext) {
        let (root, workspace, cx) = chat_workspace(cx, "native");
        let page = root.join("project/index.html");
        std::fs::write(&page, "<p>project</p>").unwrap();
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.restore_open_file(&[RestoredTabs::single(page.clone())], window, cx);
            let editor = workspace.tabs[0].editor().cloned().expect("エディタ");
            assert!(
                !editor.read(cx).html_preview_is_sandboxed(cx),
                "プロジェクトの HTML は自分のファイル＝従来どおり"
            );
            editor.update(cx, |editor, cx| editor.set_rendered_html(true, cx));
            workspace.sync_native_view_visibility(window, cx);
            assert!(editor.read(cx).html_preview_is_active(cx));

            workspace.set_chat_mode(true, window, cx);
            workspace.sync_native_view_visibility(window, cx);
            assert!(
                !editor.read(cx).html_preview_is_active(cx),
                "Chat の上にプロジェクトのプレビューが浮いて残らない"
            );

            workspace.set_chat_mode(false, window, cx);
            workspace.sync_native_view_visibility(window, cx);
            assert!(editor.read(cx).html_preview_is_active(cx));
        });
        let _ = std::fs::remove_dir_all(root);
    }

    /// ⌘N は面ごとに意味が決まる。Chat では新しいチャット（空のチャットを積み上げない）。
    #[gpui::test]
    fn cmd_n_in_chat_opens_a_new_chat(cx: &mut gpui::TestAppContext) {
        let (root, workspace, cx) = chat_workspace(cx, "cmd_n");
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.new_chat(&NewChat, window, cx);
            assert!(workspace.chat_mode(), "Chat の外から呼んだら Chat へ移る");
            workspace.new_chat(&NewChat, window, cx);
            let rows = workspace
                .chat_panel()
                .map(|panel| panel.read(cx).chat_rows().len());
            assert_eq!(rows, Some(1), "空のチャットは 1 本だけ");
        });
        let _ = std::fs::remove_dir_all(root);
    }

    /// どのモードで閉じたかは窓の状態として残る（Chat で閉じたら Chat で開く）。
    #[gpui::test]
    fn the_mode_survives_a_restart(cx: &mut gpui::TestAppContext) {
        let (root, workspace, cx) = chat_workspace(cx, "persist");
        let payload = workspace.update_in(cx, |workspace, window, cx| {
            workspace.set_chat_mode(true, window, cx);
            workspace.chrome.explorer_width = 312.0;
            workspace.chrome.chat_shown = Some("chat-42".into());
            serde_json::to_string(&workspace.persisted_state()).unwrap()
        });
        assert!(payload.contains("\"chat_mode\":true"), "{payload}");

        let (reopened, cx) = cx.add_window_view(|_, cx| {
            Workspace::new(vec![root.join("project")], Theme::dark(), None, cx)
        });
        reopened.update_in(cx, |workspace, window, cx| {
            for session in &mut workspace.project_sessions.sessions {
                session._watch = None;
                session._watch_pump = None;
            }
            workspace.restore_window_state(&payload, cx);
            assert!(!workspace.chat_mode(), "window のある描画まで待つ");
            assert_eq!(
                workspace.chrome.explorer_width, 312.0,
                "一覧（左ドック）の幅も戻る"
            );
            assert_eq!(
                workspace.chrome.chat_restore.as_deref(),
                Some("chat-42"),
                "最後に見ていたチャットへ戻る予約"
            );
            workspace.process_pending_shell_effects(window, cx);
            assert!(workspace.chat_mode());
        });
        let _ = std::fs::remove_dir_all(root);
    }

    /// Fleet サイドバーの ＋ Task を**クリック**して開いたダイアログは、入力欄にフォーカスがあること
    /// （2026-09-23 本人報告「入力できないことがある」）。ボタンの親（サイドバー）の mouse-down が
    /// 同じクリックの泡立ちで `control_focus` を取り返し、⌘N では打てるのにクリックでは打てなかった。
    #[gpui::test]
    fn clicking_add_task_leaves_the_dialog_input_focused(cx: &mut gpui::TestAppContext) {
        let root = std::env::temp_dir().join(format!(
            "necoder_add_task_focus_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"onboarded":true,"agent_prewarm":false}"#,
        )
        .unwrap();
        cx.update(|cx| {
            settings::init(Some(settings_path), None, cx);
            // Esc（`editor::Cancel`）を実キーで通すため既定 keymap を張る。
            let bindings = keymap_core::load_bindings(keymap_core::DEFAULT_KEYMAP_JSON, cx)
                .expect("既定 keymap がロードできる");
            cx.bind_keys(bindings);
        });
        let (workspace, cx) =
            cx.add_window_view(|_, cx| Workspace::new(vec![root.clone()], Theme::dark(), None, cx));
        workspace.update_in(cx, |workspace, _window, cx| {
            for session in &mut workspace.project_sessions.sessions {
                session._watch = None;
                session._watch_pump = None;
                session
                    .terminal_dock
                    .update(cx, |dock, _| dock.use_test_terminals());
            }
            workspace.chrome.fleet_mode = true;
            // 左カラムを Fleet サイドバーにする（エクスプローラが開いているとそちらが出る）。
            workspace.chrome.show_left = true;
            workspace.chrome.show_herd = true;
            workspace.seed_fleet_cells(cx);
            cx.notify();
        });
        cx.run_until_parked();
        // ＋ Task を押す前はサイドバーに居る（Esc で戻る先の確認に使う）。
        workspace.update_in(cx, |workspace, window, cx| {
            let sidebar = workspace.chrome.control_focus.clone();
            window.focus(&sidebar, cx);
        });
        cx.run_until_parked();

        let button = cx
            .debug_bounds("fleet-add-task")
            .expect("Fleet サイドバーに ＋ Task が描かれている");
        cx.simulate_mouse_down(button.center(), MouseButton::Left, gpui::Modifiers::none());
        cx.run_until_parked();

        workspace.update_in(cx, |workspace, window, cx| {
            assert!(
                workspace.chrome.new_task.is_some(),
                "＋ Task のクリックでダイアログが開く"
            );
            assert!(
                workspace.new_task_input_focused(window, cx),
                "ダイアログは出ているのに入力欄にフォーカスが無い＝打鍵が裏へ流れる"
            );
        });

        // フォーカスだけでなく、打った文字が実際に入力欄へ入る（IME と同じ入力経路）。
        cx.simulate_input("fix login");
        cx.run_until_parked();
        workspace.update_in(cx, |workspace, _window, cx| {
            assert_eq!(
                workspace.new_task_input_text(cx).as_deref(),
                Some("fix login"),
                "打鍵が ＋ Task の入力欄に入らない"
            );
        });

        // 入力欄の外（ダイアログの余白）を押しても入力欄のまま。背面の occlude が無いと、
        // 余白のクリックが裏のサイドバー / Task カードへ届いてフォーカスを取られる。
        let input_row = cx
            .debug_bounds("new-task-dialog")
            .expect("＋ Task ダイアログが描かれている");
        cx.simulate_mouse_down(
            point(input_row.origin.x + px(4.), input_row.origin.y + px(4.)),
            MouseButton::Left,
            gpui::Modifiers::none(),
        );
        cx.run_until_parked();
        workspace.update_in(cx, |workspace, window, cx| {
            assert!(
                workspace.new_task_input_focused(window, cx),
                "ダイアログの余白クリックで入力欄からフォーカスが外れた"
            );
        });

        // Esc で閉じ、押す前に居たサイドバーへフォーカスが戻る（UI-SPEC §7）。
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        workspace.update_in(cx, |workspace, window, _cx| {
            assert!(
                workspace.chrome.new_task.is_none(),
                "Esc で ＋ Task ダイアログが閉じない"
            );
            assert!(
                workspace.chrome.control_focus.is_focused(window),
                "取り消し後、押す前に居たサイドバーへフォーカスが戻らない"
            );
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        let _ = std::fs::remove_dir_all(root);
    }

    /// 独立 ACP を増やしても元の会話を置換せず、非表示・復帰・管制から同じ実体を扱う。
    /// ブリッジ（統合先のカード）: Fleet の家に入ったら編隊図が見えていて、Captain は設定ファイルを
    /// 手で書かなくても任命できる（FLEET-V2 §3.6 / §5.7）。
    #[gpui::test]
    fn the_bridge_shows_the_formation_and_lets_you_appoint_a_captain(
        cx: &mut gpui::TestAppContext,
    ) {
        let root = std::env::temp_dir().join(format!(
            "necoder_fleet_bridge_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"onboarded":true,"agent_prewarm":false}"#,
        )
        .unwrap();
        cx.update(|cx| settings::init(Some(settings_path.clone()), None, cx));
        let (workspace, cx) =
            cx.add_window_view(|_, cx| Workspace::new(vec![root.clone()], Theme::dark(), None, cx));
        workspace.update_in(cx, |workspace, window, cx| {
            for session in &mut workspace.project_sessions.sessions {
                session._watch = None;
                session._watch_pump = None;
            }
            workspace.chrome.fleet_mode = true;
            workspace.chrome.stage_width = 1500.;
            workspace.seed_fleet_cells(cx);
            assert!(workspace.project_sessions.projects[0]
                .task_space
                .is_integration());
            let space = workspace.project_sessions.projects[0].task_space.id.clone();

            // 何も選んでいない統合先は編隊図を開いている。閉じたら閉じたまま。
            assert!(matches!(
                workspace.stage_side(&space),
                Some(FleetPane::Formation { .. })
            ));
            workspace.set_stage_side(0, None, cx);
            assert!(
                workspace.stage_side(&space).is_none(),
                "× で閉じたら勝手に開き直さない"
            );
            // ⌘⇧G（系譜ヘッダの ⚑ 編隊図）で開く / もう一度で閉じる。
            workspace.toggle_formation(window, cx);
            assert!(matches!(
                workspace.stage_side(&space),
                Some(FleetPane::Formation { .. })
            ));
            workspace.toggle_formation(window, cx);
            assert!(workspace.stage_side(&space).is_none());

            // 未任命の ⌘0 は設定へ飛ばさず、ブリッジの会話ペインに任命の面を出す。
            assert!(settings::get(cx).captain_agent.is_none());
            workspace.focus_captain(&FocusCaptain, window, cx);
            assert!(workspace.chrome.captain_appointing);
            assert!(!workspace.chrome.show_settings, "設定画面へは行かない");

            // 任命（面のボタンが書くのと同じ 1 キー）→ Captain スレッドが main の panel に座る。
            settings::set_user_value(
                cx,
                "captain_agent",
                serde_json::Value::String("Claude Code".to_string()),
            )
            .expect("任命を書ける");
            workspace.chrome.captain_appointing = false;
            workspace.focus_captain(&FocusCaptain, window, cx);
            assert!(!workspace.chrome.captain_appointing);
            let panel = workspace.project_sessions.sessions[0].fleet_agents[0].clone();
            let statuses = panel.read(cx).statuses();
            let captain_thread = statuses
                .iter()
                .position(|status| captain::is_captain_thread_name(&status.name))
                .expect("Captain スレッドができる");
            assert_eq!(
                panel.read(cx).active_thread(),
                captain_thread,
                "⌘0 は Captain の会話へ寄せる"
            );
            assert!(workspace.conversation_panel(0) == panel);

            // 解任 = キーを外す（設定の「なし」と同じ経路）。
            settings::set_user_value(cx, "captain_agent", serde_json::Value::Null)
                .expect("解任を書ける");
            assert!(settings::get(cx).captain_agent.is_none());
        });
        let written = std::fs::read_to_string(&settings_path).unwrap();
        assert!(
            !written.contains("captain_agent"),
            "解任で null を残さない: {written}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Captain のテスト用の一時ディレクトリと設定。エージェントの起動コマンドは存在しないパスへ向ける
    /// （送信が本物のエージェントを起こさず、起動の失敗として畳まれる）。✳ 要約と自動命名も止める —
    /// どちらも起動コマンドの上書きを通らない一発生成（既定のエージェントの CLI）で、失敗したターンの後に
    /// 本物の `claude -p` を起こしていた（利用者のサブスクで動く）。
    fn captain_test_home(label: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "necoder_captain_{label}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"onboarded":true,"agent_prewarm":false,"captain_agent":"Claude Code",
                "tier2_summaries":false,"agent_auto_name":false,
                "agent_servers":{"claude":{"type":"custom","command":"/nonexistent/necoder-test-agent"}}}"#,
        )
        .unwrap();
        (root, settings_path)
    }

    /// Captain に渡すのは台帳の未読（FLEET-V2 §5.3）: 途中経過だけなら起こさずに位置だけ進め、
    /// 采配に要る出来事は 1 通で届ける。表示中のタブは奪わない。位置を進めるのはターンが成功して終わった時だけ。
    #[gpui::test]
    fn captain_wakes_deliver_the_unread_ledger_and_keep_the_cursor_until_the_turn_ends(
        cx: &mut gpui::TestAppContext,
    ) {
        let (root, settings_path) = captain_test_home("wake");
        let project = root.join("repo");
        std::fs::create_dir_all(&project).unwrap();
        cx.update(|cx| settings::init(Some(settings_path.clone()), None, cx));
        let storage = storage::Storage::open(&root.join("necoder.db")).unwrap();
        let persistence = WindowPersistence {
            storage: Some(storage.clone()),
            window_id: Some("w1".to_string()),
        };
        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new(vec![project.clone()], Theme::dark(), Some(persistence), cx)
        });
        let settle = |cx: &mut gpui::VisualTestContext| {
            cx.executor()
                .advance_clock(std::time::Duration::from_secs(3));
            cx.run_until_parked();
        };
        settle(cx);
        let repository = workspace.update(cx, |workspace, _| {
            for session in &mut workspace.project_sessions.sessions {
                session._watch = None;
                session._watch_pump = None;
            }
            workspace.project_sessions.projects[0]
                .repository_key()
                .to_string()
        });
        storage
            .upsert_task_space(&storage::TaskSpaceRecord {
                id: "space-rope".into(),
                repository_id: repository.clone(),
                root: root.join("repo-worktrees/rope"),
                branch: Some("task/rope".into()),
                title: "rope 設計".into(),
                kind: SpaceKind::Task,
                phase: TaskPhase::Working,
                base_oid: None,
                head_oid: None,
                result_summary: None,
                depends_on: Vec::new(),
                parent: None,
                created_at: 1,
                updated_at: 1,
            })
            .unwrap();
        // 初めての任命: 位置はその時点の末尾から（過去の全履歴は渡さない）。
        workspace.update(cx, |workspace, cx| {
            workspace.request_captain_wake(&repository, cx)
        });
        settle(cx);
        let start = storage.load_captain_cursor(&repository).unwrap();
        assert!(start.is_some(), "初回に位置を作る");

        // 途中経過だけなら起こさない（位置だけ進める）。
        let working = storage
            .append_task_event("space-rope", "phase_changed", r#"{"phase":"working"}"#)
            .unwrap();
        workspace.update(cx, |workspace, cx| {
            workspace.request_captain_wake(&repository, cx)
        });
        settle(cx);
        assert_eq!(
            storage.load_captain_cursor(&repository).unwrap(),
            Some(working)
        );
        let panel = workspace.update(cx, |workspace, _| {
            workspace.project_sessions.sessions[0].fleet_agents[0].clone()
        });
        assert!(panel.read_with(cx, |panel, _| panel
            .seat_thread(captain::CAPTAIN_SEAT)
            .is_none()));

        // 采配に要る出来事は 1 通で届く。人間が別のスレッドを見ていても表示を奪わない。
        let other = panel.update(cx, |panel, cx| panel.new_thread_index(cx));
        let review = storage
            .append_task_event(
                "space-rope",
                "phase_changed",
                r#"{"phase":"review_ready","digest":"ropey に置き換えた"}"#,
            )
            .unwrap();
        workspace.update(cx, |workspace, cx| {
            workspace.request_captain_wake(&repository, cx)
        });
        settle(cx);
        panel.read_with(cx, |panel, _| {
            let seat = panel
                .seat_thread(captain::CAPTAIN_SEAT)
                .expect("Captain が席に座る");
            // 知らせは人の発話（▸）ではなく necoder の知らせ（◇ の行・§3.6）として積まれ、「頼んだこと」に
            // ならない（このテストではターンが失敗で終わるので、失敗の行が後ろに付く）。
            let lines = panel.transcript_lines(seat, usize::MAX);
            assert!(
                lines.iter().all(|(bullet, _)| bullet.as_ref() != "▸"),
                "{lines:?}"
            );
            let delivered = lines
                .iter()
                .rev()
                .find(|(bullet, _)| bullet.as_ref() == "◇")
                .map(|(_, text)| text.clone())
                .expect("知らせが transcript に積まれる");
            assert!(
                delivered.contains(&format!(
                    "#{review} space-rope rope 設計: → review_ready — ropey に置き換えた"
                )),
                "{delivered}"
            );
            assert!(
                !delivered.contains("working"),
                "途中経過は載せない: {delivered}"
            );
            assert!(
                panel.statuses()[seat].last_prompt.is_none(),
                "知らせは頼んだことではない"
            );
            assert_eq!(
                panel.active_thread(),
                other,
                "知らせは表示中のタブを奪わない"
            );
        });
        // このテストの設定ではエージェントを起こせない＝ターンは失敗で終わる → 位置は進めない（次の wake で再送）。
        assert_eq!(
            storage.load_captain_cursor(&repository).unwrap(),
            Some(working)
        );

        // 成功したターンの終わりで、渡した所まで「読んだ」と書く。
        workspace.update(cx, |workspace, cx| {
            workspace
                .chrome
                .captain_inflight
                .insert(repository.clone(), review);
            workspace.finish_captain_turn(0, true, cx);
        });
        settle(cx);
        assert_eq!(
            storage.load_captain_cursor(&repository).unwrap(),
            Some(review)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 分解案の承認（FLEET-V2 §5.5）: 印を付けた行だけが本物の worktree とブランチになり、`⚑` 帰属が付く。
    /// 裁いた案は DB の pending から消え、台帳に `proposal_approved` と `captain_task` が積まれる。
    #[gpui::test]
    fn approving_a_proposal_creates_only_the_chosen_rows_as_marked_tasks(
        cx: &mut gpui::TestAppContext,
    ) {
        let (root, settings_path) = captain_test_home("approve");
        let project = root.join("repo");
        std::fs::create_dir_all(&project).unwrap();
        let git = |args: &[&str]| {
            let status = child_process::command("git")
                .args([
                    "-c",
                    "user.name=test",
                    "-c",
                    "user.email=test@example.invalid",
                ])
                .args(args)
                .current_dir(&project)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        git(&["init", "-q"]);
        std::fs::write(
            project.join("calc.py"),
            "def add(a, b):\n    return a + b\n",
        )
        .unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-qm", "initial"]);
        cx.update(|cx| settings::init(Some(settings_path.clone()), None, cx));
        let storage = storage::Storage::open(&root.join("necoder.db")).unwrap();
        let persistence = WindowPersistence {
            storage: Some(storage.clone()),
            window_id: Some("w1".to_string()),
        };
        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new(vec![project.clone()], Theme::dark(), Some(persistence), cx)
        });
        cx.run_until_parked();
        let repository = workspace.update(cx, |workspace, _| {
            for session in &mut workspace.project_sessions.sessions {
                session._watch = None;
                session._watch_pump = None;
            }
            workspace.project_sessions.projects[0]
                .repository_key()
                .to_string()
        });
        let tasks = vec![
            ProposedTask {
                title: "割り算を足す".into(),
                goal: "calc.py に divide を足す".into(),
                done_when: "pytest が通る".into(),
                scope: Some("calc.py".into()),
                agent: None,
            },
            ProposedTask {
                title: "README を書く".into(),
                goal: "使い方を書く".into(),
                done_when: "README.md がある".into(),
                scope: None,
                agent: None,
            },
        ];
        let record = storage::CaptainProposalRecord {
            id: new_proposal_id(),
            repository_id: repository.clone(),
            root: project.clone(),
            note: Some("独立した 2 本".into()),
            tasks: serde_json::to_string(&tasks).unwrap(),
            status: storage::ProposalStatus::Pending,
            outcome: None,
            created_at: 1,
            resolved_at: None,
        };
        storage.insert_captain_proposal(&record).unwrap();
        let proposal_id = record.id.clone();
        workspace.update(cx, |workspace, cx| {
            workspace.add_captain_proposal(
                captain_proposals::CaptainProposal::from_record(record).unwrap(),
                cx,
            );
            assert_eq!(
                workspace.attention_badge_count(cx),
                1,
                "Editor 画面のバッジにも数える"
            );
            assert!(workspace
                .control_attention_queue(cx)
                .iter()
                .any(|item| matches!(
                    &item.kind,
                    control_view::AttentionKind::Proposal { rows: 2, .. }
                )));
            workspace.toggle_proposal_row(&proposal_id, 1, cx);
            workspace.approve_captain_proposal(&proposal_id, cx);
            assert!(
                workspace.chrome.captain_proposals.is_empty(),
                "二度押しできない"
            );
        });
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(3));
        cx.run_until_parked();
        assert!(storage.load_pending_captain_proposals().unwrap().is_empty());
        workspace.update(cx, |workspace, _| {
            // ＋ Task と同じ作成中の行を通って作り終えた（O20）。舞台は奪わない（fan-out ではない）。
            assert!(
                workspace.chrome.task_creations.is_empty(),
                "作成中の行は作り終えたら消える"
            );
            assert!(
                workspace.chrome.stage_pinned.is_empty(),
                "分解案の承認は舞台に並べない"
            );
        });
        let created = workspace.update(cx, |workspace, _| {
            workspace
                .project_sessions
                .projects
                .iter()
                .filter(|slot| !slot.task_space.is_integration())
                .map(|slot| {
                    (
                        slot.task_space.title.to_string(),
                        slot.task_space.captain_origin,
                        slot.task_space.id.0.clone(),
                        slot.worktree.root().to_path_buf(),
                    )
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(created.len(), 1, "印を外した行は切らない: {created:?}");
        let (title, captain_origin, task_id, worktree) = &created[0];
        assert_eq!(title, "割り算を足す");
        assert!(captain_origin, "⚑ 帰属");
        assert!(worktree.join("calc.py").exists(), "本物の worktree");
        assert!(storage
            .load_task_ids_with_event("captain_task")
            .unwrap()
            .contains(task_id));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[gpui::test]
    fn fleet_panes_keep_their_threads_and_remote_targets(cx: &mut gpui::TestAppContext) {
        let root = std::env::temp_dir().join(format!(
            "necoder_fleet_panes_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"onboarded":true,"agent_prewarm":false}"#,
        )
        .unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));
        let (workspace, cx) =
            cx.add_window_view(|_, cx| Workspace::new(vec![root.clone()], Theme::dark(), None, cx));
        workspace.update_in(cx, |workspace, window, cx| {
            for session in &mut workspace.project_sessions.sessions {
                session._watch = None;
                session._watch_pump = None;
                // 端末は PTY 無しで作る。実シェルを起こすと、そのリーダースレッドが
                // `gpui::test` のスケジューラに割り込んで「not deterministic」で落ちる
                // （CI の遅い機械で頻発・2026-09-18）。
                session
                    .terminal_dock
                    .update(cx, |dock, _| dock.use_test_terminals());
            }
            workspace.chrome.fleet_mode = true;
            workspace.seed_fleet_cells(cx);
            let original = workspace.fleet_cell_agent(0).unwrap();
            original.update(cx, |panel, cx| { panel.ensure_named_thread("original", &[], "Claude Code", cx); });
            workspace.add_fleet_agent(cx);
            let added = workspace.fleet_cell_agent(1).unwrap();
            added.update(cx, |panel, cx| { panel.ensure_named_thread("added", &[], "Claude Code", cx); });
            workspace.add_fleet_agent(cx);
            assert_eq!(workspace.chrome.fleet_cells.len(), 3);
            assert!(workspace.fleet_cell_agent(0).unwrap() == original);
            assert!(workspace.fleet_cell_agent(1).unwrap() == added);
            assert!(original != added);
            assert_eq!(original.read(cx).active_thread_name().as_deref(), Some("original"));

            workspace.close_fleet_cell(1, cx);
            assert_eq!(workspace.project_sessions.sessions[0].fleet_agents.len(), 3);
            workspace.project_sessions.sessions[0].agent_panel = added.clone();
            workspace.reveal_agent_in_fleet(0, added.read(cx).active_thread(), window, cx);
            assert_eq!(workspace.chrome.fleet_cells.len(), 3);
            assert!(workspace.fleet_cell_agent(2).unwrap() == added);

            // 舞台（F2）: セルが何枚あっても Task カードは 1 Task につき 1 枚。ピンしても同じ Task は
            // 重複せず、幅が 420px × 列数に足りなければ列数を落とす（FLEET-V2 §3.4）。
            let space = workspace.project_sessions.projects[0].task_space.id.clone();
            workspace.chrome.stage_width = 1500.;
            assert_eq!(workspace.stage_cards().len(), 1);
            workspace.toggle_stage_pin(space.clone(), cx);
            assert_eq!(workspace.chrome.stage_columns, 2, "ピンで 2 列以上に広がる");
            assert_eq!(workspace.stage_cards().len(), 1, "ピン + 選択中が同じ Task なら 1 枚");
            // ピンと列数は窓セッションに残り、復元で戻る（O21）。
            let saved = workspace.persisted_state();
            assert_eq!(saved.stage_pinned, vec![space.as_str().to_string()]);
            assert_eq!(saved.stage_columns, 2);
            let payload = serde_json::to_string(&saved).unwrap();
            workspace.chrome.stage_pinned.clear();
            workspace.chrome.stage_columns = 1;
            workspace.restore_window_state(&payload, cx);
            assert_eq!(workspace.chrome.stage_pinned, vec![space.clone()], "再起動後もピンが残る");
            assert_eq!(workspace.chrome.stage_columns, 2);
            workspace.chrome.stage_columns = 3;
            workspace.chrome.stage_width = 800.;
            assert!(workspace.stage_cards().len() <= 1, "幅が足りなければ列数を落とす");
            workspace.toggle_stage_pin(space, cx);
            assert!(workspace.chrome.stage_pinned.is_empty(), "もう一度 ◫ で外れる");
            // Task 内のタブ（F2）: 選んだ面は Task ごとに覚え、カードは増えない。
            let cells_before = workspace.chrome.fleet_cells.len();
            workspace.add_terminal_to_selected_task(cx);
            assert_eq!(workspace.chrome.fleet_cells.len(), cells_before + 1, "端末は fleet_cells に実体として残る");
            assert_eq!(workspace.stage_cards().len(), 1, "が、舞台のカードは 1 枚のまま");
            // サイドペイン（§3.5）: 端末を足すと横に開く。開いても会話の相手は動かず、閉じれば会話に戻る。
            let space = workspace.project_sessions.projects[0].task_space.id.clone();
            assert!(matches!(workspace.stage_side(&space), Some(FleetPane::Shell { .. })));
            assert!(workspace.conversation_panel(0) == added, "サイドペインを開いても操作先のまま");
            workspace.chrome.stage_width = 1500.;
            assert!(workspace.stage_card_is_wide(), "1 枚 1500px なら会話と分割できる");
            workspace.chrome.stage_width = 800.;
            assert!(!workspace.stage_card_is_wide(), "狭ければサイドペインが全面に出る");
            workspace.set_stage_side(0, None, cx);
            assert!(workspace.stage_side(&space).is_none());
            assert!(workspace.conversation_panel(0) == added);

            let (sender, receiver) = std::sync::mpsc::channel();
            workspace.handle_remote_control("remote_snapshot", serde_json::json!({}), sender, cx);
            let snapshot = receiver.try_recv().unwrap();
            let result = &snapshot["result"];
            let threads = result["projects"][0]["threads"].as_array().unwrap();
            assert_eq!(threads.len(), workspace.project_sessions.sessions[0].agent_statuses(cx).len());
            let thread = threads.iter().find(|thread| thread["name"] == "added").unwrap();
            workspace.project_sessions.sessions[0].agent_panel = original;
            let (sender, receiver) = std::sync::mpsc::channel();
            workspace.handle_remote_control("remote_thread", serde_json::json!({
                "instance_id": result["instance_id"], "task_id": result["projects"][0]["id"], "thread_id": thread["id"]
            }), sender, cx);
            assert_eq!(receiver.try_recv().unwrap()["ok"], true, "選択外のペインも固定 ID で参照できる");
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
        workspace.update_in(cx, |workspace, _, _| {
            for session in &mut workspace.project_sessions.sessions {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        let _ = std::fs::remove_dir_all(root);
    }

    #[gpui::test]
    fn local_and_remote_root_render_never_call_host(cx: &mut gpui::TestAppContext) {
        let root = std::env::temp_dir().join(format!(
            "necoder_workspace_render_audit_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("audit.txt"), "render audit\n").unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));

        let local = Arc::new(RenderAuditHost::new(false));
        let remote = Arc::new(RenderAuditHost::new(true));
        let sources = vec![
            ProjectSource::new(local.clone(), root.clone()),
            ProjectSource::new(remote.clone(), root.clone()),
        ];
        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new_sources(sources, Theme::dark(), None, cx)
        });

        local.arm();
        remote.arm();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        local.disarm();
        remote.disarm();
        assert_eq!(local.calls(), 0, "local Render must use cached data only");
        assert_eq!(
            remote.calls(),
            0,
            "inactive remote session must not be queried"
        );

        workspace.update_in(cx, |workspace, window, cx| {
            workspace.switch_project(1, window, cx);
        });
        cx.run_until_parked();
        local.arm();
        remote.arm();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        local.disarm();
        remote.disarm();
        assert_eq!(
            local.calls(),
            0,
            "inactive local session must not be queried"
        );
        assert_eq!(remote.calls(), 0, "remote Render must use cached data only");

        // 上のテストと同じ teardown race 回避（watcher を root 削除より先に落とす）。
        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn inline_edit_diff_lines_marks_changes_and_truncates() {
        // 変更を +/- で表示（受入: 「その場に diff 表示」の中身・M12-8）。
        let old_text = "fn get() -> u32 {\n    42\n}\n";
        let new_text = "fn get() -> Result<u32, Error> {\n    Ok(42)\n}\n";
        let lines = inline_edit_diff_lines(old_text, new_text, 14);
        assert!(lines
            .iter()
            .any(|line| line.starts_with("-fn get() -> u32")));
        assert!(lines
            .iter()
            .any(|line| line.starts_with("+fn get() -> Result")));
        // ファイルヘッダ（---/+++）は出さない。@@ は ··· に置換。
        assert!(!lines
            .iter()
            .any(|line| line.starts_with("---") || line.starts_with("+++")));
        assert!(!lines.iter().any(|line| line.starts_with("@@")));

        // 同一テキストは「変更なし」。
        let same = inline_edit_diff_lines("a\n", "a\n", 14);
        assert_eq!(same.len(), 1);

        // 長い diff は中央省略で max_lines+? に収まる（head + 省略行 + tail = max_lines）。
        let old_long: String = (0..40).map(|i| format!("line{i}\n")).collect();
        let new_long: String = (0..40).map(|i| format!("changed{i}\n")).collect();
        let truncated = inline_edit_diff_lines(&old_long, &new_long, 14);
        assert_eq!(truncated.len(), 14);
        assert!(truncated.iter().any(|line| line.starts_with("··· (+")));
    }

    #[test]
    fn parse_completion_items_handles_array_and_list() {
        // Array 形式 + textEdit/insertText/label の優先順。
        let array = json!([
            { "label": "push_str", "kind": 2, "detail": "fn", "textEdit": { "newText": "push_str(${0})" } },
            { "label": "len", "kind": 2, "insertText": "len()" },
            { "label": "Vec", "kind": 22 }
        ]);
        let items = parse_completion_items(&array);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].label.as_ref(), "push_str");
        assert_eq!(items[0].insert_text, "push_str(${0})"); // textEdit 優先
        assert_eq!(items[0].kind.as_ref(), "fn");
        assert_eq!(items[1].insert_text, "len()"); // insertText
        assert_eq!(items[2].insert_text, "Vec"); // label fallback
        assert_eq!(items[2].kind.as_ref(), "type"); // kind 22 = Struct

        // List 形式（items フィールド）。
        let list = json!({ "isIncomplete": false, "items": [ { "label": "x" } ] });
        assert_eq!(parse_completion_items(&list).len(), 1);
    }

    #[test]
    fn locations_group_by_file_with_preview_lines() {
        let dir = std::env::temp_dir().join(format!("necoder_refs_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.rs");
        std::fs::write(&file, "struct Thing;\nfn use_it(t: Thing) {}\n").unwrap();
        let uri = format!("file://{}", file.display());
        let value = json!([
            { "uri": uri, "range": { "start": {"line": 0, "character": 7}, "end": {"line": 0, "character": 12} } },
            { "uri": uri, "range": { "start": {"line": 1, "character": 13}, "end": {"line": 1, "character": 18} } }
        ]);
        let results = locations_to_file_matches(host::LocalHost::shared().as_ref(), &value);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].matches.len(), 2);
        assert_eq!(results[0].matches[0].line, 0);
        assert_eq!(results[0].matches[0].line_text, "struct Thing;");
        assert_eq!(results[0].matches[1].column, 13);
        assert_eq!(results[0].matches[1].byte_range.len(), 5); // "Thing"
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn completion_trigger_classification() {
        use CompletionTrigger::*;
        // 識別子文字（英数・_）
        assert_eq!(classify_completion_trigger("a", "bufa"), Identifier);
        assert_eq!(classify_completion_trigger("_", "x_"), Identifier);
        assert_eq!(classify_completion_trigger("9", "v9"), Identifier);
        // `.` は常に新規トリガ
        assert_eq!(classify_completion_trigger(".", "buf."), Fresh);
        // `::` は 2 個目の `:` で発火（1 個目では出さない）
        assert_eq!(classify_completion_trigger(":", "theme_core:"), None);
        assert_eq!(classify_completion_trigger(":", "theme_core::"), Fresh);
        // IME 確定（複数文字・非 ASCII）や記号はトリガしない
        assert_eq!(classify_completion_trigger("日本語", "日本語"), None);
        assert_eq!(classify_completion_trigger(" ", "fn "), None);
        assert_eq!(classify_completion_trigger("(", "call("), None);
        // IME 確定でも末尾が識別子ならトリガ（"buf" をまとめて確定した場合）
        assert_eq!(classify_completion_trigger("buf", "buf"), Identifier);
    }

    #[test]
    fn completion_filter_narrows_by_prefix() {
        let item = |label: &str| CompletionItem {
            label: SharedString::from(label.to_string()),
            insert_text: label.to_string(),
            detail: None,
            kind: SharedString::from("fn"),
            caret: None,
        };
        let items = vec![item("push"), item("push_str"), item("Pop"), item("insert")];
        assert_eq!(filter_completion_indices(&items, "pu"), vec![0, 1]);
        assert_eq!(filter_completion_indices(&items, "PO"), vec![2]); // 大小無視
        assert!(filter_completion_indices(&items, "zz").is_empty());
        assert_eq!(filter_completion_indices(&items, "").len(), 4);
    }

    /// テーマの色の上書き（`theme_overrides`）だけが変わった時は、テーマを読み直さずに当て直す。
    /// themes フォルダから引けないテーマ（Windows / Linux で設定画面から選んだユーザーテーマは、
    /// 置き場の違いでここに当たる）を使っていても、necoder Dark へ戻らない。
    #[gpui::test]
    fn theme_overrides_reapply_without_reloading_the_theme(cx: &mut gpui::TestAppContext) {
        let root = std::env::temp_dir().join(format!(
            "necoder_workspace_theme_overrides_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let settings_path = root.join("settings.json");
        std::fs::write(&settings_path, r#"{"onboarded":true}"#).unwrap();
        cx.update(|cx| settings::init(Some(settings_path), None, cx));
        let (workspace, cx) = cx.add_window_view(|_window, cx| {
            Workspace::new(vec![root.clone()], Theme::dark(), None, cx)
        });
        cx.run_until_parked();

        let mut custom = Theme::dark();
        custom.name = "Midnight".into();
        workspace.update(cx, |workspace, cx| workspace.apply_base_theme(custom, cx));
        cx.update(|_window, cx| {
            settings::set_user_value(cx, "theme", json!("Midnight")).unwrap();
            settings::set_theme_override(cx, "Midnight", "bg1", Some("#101010")).unwrap();
        });
        cx.run_until_parked();
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(
                workspace.theme.name.as_ref(),
                "Midnight",
                "読み直して necoder Dark へ戻らない"
            );
            assert_eq!(workspace.theme.bg1, theme_core::color_from_hex(0x101010));
            assert_eq!(
                workspace.theme_base.bg1,
                Theme::dark().bg1,
                "上書き前のテーマは変えない"
            );
        });

        cx.update(|_window, cx| settings::forget_theme_overrides(cx, "Midnight").unwrap());
        cx.run_until_parked();
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(workspace.theme.bg1, Theme::dark().bg1, "上書きを消すと戻る");
        });

        // 他のテストと同じ teardown race 回避（watcher を root 削除より先に落とす）。
        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        let _ = std::fs::remove_dir_all(root);
    }

    /// ⌘F バーの検証用: `notes.txt` を開いてエディタにフォーカスした窓（既定 keymap の `platform` 版）。
    fn buffer_search_fixture(
        cx: &mut gpui::TestAppContext,
        platform: keymap_core::KeymapPlatform,
    ) -> (Entity<Workspace>, &mut gpui::VisualTestContext, PathBuf) {
        let (workspace, _terminal, cx, root) = terminal_key_fixture(cx, platform);
        let notes = root.join("notes.txt");
        std::fs::write(&notes, "hello world\nhello again\nこんにちは\n").unwrap();
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_file_sync(notes, window, cx);
            let editor = workspace.active_editor().unwrap();
            window.focus(&editor.read(cx).focus_handle(cx), cx);
        });
        cx.run_until_parked();
        (workspace, cx, root)
    }

    fn finish_buffer_search_test(
        workspace: &Entity<Workspace>,
        cx: &mut gpui::VisualTestContext,
        root: PathBuf,
    ) {
        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in workspace.project_sessions.sessions.iter_mut() {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        if let Err(error) = std::fs::remove_dir_all(&root) {
            eprintln!("一時ディレクトリを消せない（{}）: {error}", root.display());
        }
    }

    /// ⌘F バーの（検索語, 置換, マッチ数, 現在マッチ, 置換の欄を打っているか）。
    fn buffer_search_values(
        workspace: &Entity<Workspace>,
        cx: &mut gpui::VisualTestContext,
    ) -> (String, String, usize, usize, bool) {
        cx.run_until_parked();
        workspace.read_with(cx, |workspace, _| {
            let state = workspace
                .buffer_search
                .as_ref()
                .expect("⌘F バーが開いている");
            (
                state.query.clone(),
                state.replace.clone(),
                state.matches.len(),
                state.current,
                state.editing_replace,
            )
        })
    }

    fn active_editor_text(
        workspace: &Entity<Workspace>,
        cx: &mut gpui::VisualTestContext,
    ) -> String {
        workspace.read_with(cx, |workspace, cx| {
            workspace.active_editor().unwrap().read(cx).plain_text()
        })
    }

    /// IME の確定文字を、打鍵の文字としてではなく**窓の入力ハンドラ**へ届ける。Linux（Wayland）の
    /// ibus-mozc 等はこの経路で来るので、入力ハンドラの無い欄では捨てられる。テスト窓には IME の
    /// 口が無いため、打鍵として拾われない修飾（fn）を付けて入力ハンドラまで落とす。
    fn commit_ime_text(text: &str, cx: &mut gpui::VisualTestContext) {
        cx.update(|window, cx| {
            window.dispatch_keystroke(
                gpui::Keystroke {
                    modifiers: gpui::Modifiers::function(),
                    key: "ime".into(),
                    key_char: Some(text.into()),
                },
                cx,
            );
        });
        cx.run_until_parked();
    }

    /// IME の確定文字が検索語と置換の欄に入る。以前のバーは `on_key_down` の `key_char` を拾うだけで
    /// 入力ハンドラを持たず、Linux で IME が有効だと何も入らなかった。
    #[gpui::test]
    fn buffer_search_bar_accepts_committed_ime_text(cx: &mut gpui::TestAppContext) {
        let (workspace, cx, root) = buffer_search_fixture(cx, keymap_core::KeymapPlatform::Windows);
        let before = active_editor_text(&workspace, cx);
        cx.simulate_keystrokes("ctrl-f");
        commit_ime_text("こんにちは", cx);
        let (query, _, matches, ..) = buffer_search_values(&workspace, cx);
        assert_eq!(query, "こんにちは", "確定文字が検索語に入る");
        assert_eq!(matches, 1);

        cx.simulate_keystrokes("ctrl-h");
        commit_ime_text("さようなら", cx);
        let (query, replace, ..) = buffer_search_values(&workspace, cx);
        assert_eq!(query, "こんにちは");
        assert_eq!(replace, "さようなら", "確定文字が置換の欄に入る");
        assert_eq!(
            active_editor_text(&workspace, cx),
            before,
            "裏のエディタには入らない"
        );
        cx.simulate_keystrokes("enter");
        assert_eq!(
            active_editor_text(&workspace, cx),
            "hello world\nhello again\nさようなら\n",
            "置換の欄の ⏎ = 1 件置換"
        );
        finish_buffer_search_test(&workspace, cx, root);
    }

    /// macOS の keymap での ⌘F バーの操作（打鍵・⏎ / ⇧⏎・⌘V・Tab・⌘⏎・esc）。
    #[gpui::test]
    fn buffer_search_bar_keys_with_the_mac_keymap(cx: &mut gpui::TestAppContext) {
        let (workspace, cx, root) = buffer_search_fixture(cx, keymap_core::KeymapPlatform::MacOs);
        let before = active_editor_text(&workspace, cx);
        let selection = |workspace: &Entity<Workspace>, cx: &mut gpui::VisualTestContext| {
            workspace.read_with(cx, |workspace, cx| {
                let editor = workspace.active_editor().unwrap();
                let selection = editor.read(cx).buffer().selections()[0];
                selection.range()
            })
        };
        cx.simulate_keystrokes("right");
        assert_eq!(selection(&workspace, cx), 1..1);

        cx.simulate_keystrokes("cmd-f");
        cx.simulate_input("hellox");
        cx.simulate_keystrokes("backspace");
        let values = buffer_search_values(&workspace, cx);
        assert_eq!((values.0.as_str(), values.2), ("hello", 2));
        // キャレット（1 文字目の後ろ）から後ろで最初の一致が現在マッチ。⏎ = 次・⇧⏎ = 前。
        let current = values.3;
        cx.simulate_keystrokes("enter");
        assert_eq!(buffer_search_values(&workspace, cx).3, 1 - current);
        cx.simulate_keystrokes("shift-enter");
        assert_eq!(buffer_search_values(&workspace, cx).3, current);
        assert_eq!(buffer_search_values(&workspace, cx).0, "hello");

        // 置換行が無い間の Tab と ⌘⏎ は何もしない。
        cx.simulate_keystrokes("tab cmd-enter");
        let values = buffer_search_values(&workspace, cx);
        assert_eq!((values.0.as_str(), values.4), ("hello", false));
        assert_eq!(active_editor_text(&workspace, cx), before);

        // esc = 開いた位置へ戻って閉じる。
        cx.simulate_keystrokes("escape");
        assert!(workspace.read_with(cx, |workspace, _| workspace.buffer_search.is_none()));
        assert_eq!(selection(&workspace, cx), 1..1);

        // エディタの選択が語の初期値。続けて打つと語の後ろに付く。
        cx.simulate_keystrokes("cmd-left shift-right shift-right shift-right cmd-f");
        assert_eq!(buffer_search_values(&workspace, cx).0, "hel");
        cx.simulate_input("lo");
        assert_eq!(buffer_search_values(&workspace, cx).0, "hello");

        // ⌥⌘F で置換行。Tab / ⇧Tab で欄を入れ替え、⌘V は打つ先の欄へ入る。
        cx.simulate_keystrokes("cmd-alt-f");
        assert!(buffer_search_values(&workspace, cx).4);
        cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("bye".into())));
        cx.simulate_keystrokes("cmd-v");
        assert_eq!(buffer_search_values(&workspace, cx).1, "bye");
        cx.simulate_keystrokes("tab");
        assert!(!buffer_search_values(&workspace, cx).4);
        cx.update(|_, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(" world\nhello".into()))
        });
        cx.simulate_keystrokes("cmd-v");
        let values = buffer_search_values(&workspace, cx);
        assert_eq!(values.0, "hello world\nhello", "複数行もそのまま貼れる");
        assert_eq!(
            (values.1.as_str(), values.2),
            ("bye", 1),
            "行をまたいで探す"
        );
        for _ in 0..12 {
            cx.simulate_keystrokes("backspace");
        }
        assert_eq!(buffer_search_values(&workspace, cx).0, "hello");
        cx.simulate_keystrokes("shift-tab");
        assert!(buffer_search_values(&workspace, cx).4);
        cx.simulate_input("!");
        assert_eq!(buffer_search_values(&workspace, cx).1, "bye!");

        // ⌘⏎ = 全置換（どちらの欄からでも）。
        cx.simulate_keystrokes("cmd-enter");
        assert_eq!(
            active_editor_text(&workspace, cx),
            "bye! world\nbye! again\nこんにちは\n"
        );
        finish_buffer_search_test(&workspace, cx, root);
    }

    /// IME の変換中は探さず確定で探す。変換中の ⏎ 系 / esc はバーの操作にしない。
    #[gpui::test]
    fn buffer_search_bar_waits_for_the_ime_to_commit(cx: &mut gpui::TestAppContext) {
        use gpui::EntityInputHandler as _;
        let (workspace, cx, root) = buffer_search_fixture(cx, keymap_core::KeymapPlatform::Windows);
        let before = active_editor_text(&workspace, cx);
        cx.simulate_keystrokes("ctrl-h");
        let (query_input, replace_input) = workspace.read_with(cx, |workspace, _| {
            let state = workspace.buffer_search.as_ref().unwrap();
            (state.query_input.clone(), state.replace_input.clone())
        });
        let is_focused = |input: &Entity<EditorView>, cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| input.read(cx).focus_handle(cx).is_focused(window))
        };
        // IME の文字はフォーカスのある欄の入力ハンドラへ届く。
        assert!(is_focused(&replace_input, cx));
        cx.simulate_keystrokes("tab");
        assert!(is_focused(&query_input, cx));

        query_input.update_in(cx, |input, window, cx| {
            input.replace_and_mark_text_in_range(None, "こんに", None, window, cx)
        });
        let (query, _, matches, ..) = buffer_search_values(&workspace, cx);
        assert_eq!((query.as_str(), matches), ("", 0), "変換中は探さない");
        cx.simulate_keystrokes("shift-enter ctrl-enter escape");
        assert!(
            query_input.read_with(cx, |input, _| input.has_marked_text()),
            "変換中の文字が残る"
        );
        assert_eq!(active_editor_text(&workspace, cx), before);
        query_input.update_in(cx, |input, window, cx| {
            input.replace_text_in_range(None, "こんにちは", window, cx)
        });
        let (query, _, matches, ..) = buffer_search_values(&workspace, cx);
        assert_eq!((query.as_str(), matches), ("こんにちは", 1), "確定で探す");

        cx.simulate_keystrokes("tab");
        replace_input.update_in(cx, |input, window, cx| {
            input.replace_and_mark_text_in_range(None, "さよ", None, window, cx)
        });
        assert_eq!(buffer_search_values(&workspace, cx).1, "");
        replace_input.update_in(cx, |input, window, cx| {
            input.replace_text_in_range(None, "さようなら", window, cx)
        });
        assert_eq!(buffer_search_values(&workspace, cx).1, "さようなら");
        cx.simulate_keystrokes("ctrl-enter");
        assert_eq!(
            active_editor_text(&workspace, cx),
            "hello world\nhello again\nさようなら\n"
        );
        cx.simulate_keystrokes("escape");
        assert!(workspace.read_with(cx, |workspace, _| workspace.buffer_search.is_none()));
        finish_buffer_search_test(&workspace, cx, root);
    }
}
