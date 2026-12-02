//! necoder（ねこーだー）— GPUI ベースの自作エディタ。エントリポイント。
//!
//! `necoder [<path>...]` で各 path をプロジェクト（レール項目）として開く。file を渡すと親を
//! プロジェクト、その file をエディタに開く。引数無しは前回の窓（necoder.db の `window_sessions`）を全て復元する。

// Windows では GUI アプリとして作る（付けないと黒いコンソール窓が付いてくる・console.rs）。
// 子プロセスは child_process::command で作り、コンソール窓を出さない。
#![windows_subsystem = "windows"]

use gpui::{
    actions, point, prelude::*, px, size, App, Bounds, Focusable, TitlebarOptions, WindowBounds,
    WindowOptions,
};
use gpui_platform::application;
use host::{RemoteHost, SshProject};
use std::path::{Path, PathBuf};

/// `SSH_ASKPASS` 委譲（GUI から起こす ssh のパスワード入力）。
mod askpass;
/// ターミナル用 `ne` コマンド（`necoder cli` / `install-cli` / `uninstall-cli`）。
mod cli;
/// Windows: 端末から CLI として使う時に親のコンソールへ繋ぐ。
mod console;
#[cfg(target_os = "linux")]
mod desktop_entry;
mod fleet;
/// MCP サーバ（`necoder mcp`）。AI エージェントがプロジェクトを操作する口。
mod mcp;
/// macOS ネイティブメニューバー（M13）。
mod menus;
/// macOS: Dock / AppleScript の「終了」を ⌘Q と同じ確認へ回す（O4）。
#[cfg(target_os = "macos")]
mod quit_hook;
/// エージェント向け skill（`necoder skills get|install|list`）。
mod skills;
/// 起動中の GUI の端末の一覧・読み取り・送信・待機（`necoder terminal …`）。
mod terminal;
use std::time::Instant;
use workspace::{ProjectSource, RestoredTabs, WindowPersistence, Workspace};

actions!(necoder, [Quit]);

/// 前回状態の SSH project を**繋がずに** source にする（起動を止めないため）。
///
/// 保存済みの root をそのまま使い、ssh は窓が出た後の最初の要求で起こす。root が空
/// （＝ `$HOME` を解決しないと決まらない）ときだけは、接続しないと開く場所が決まらないので
/// 通常の接続にフォールバックする。
fn restore_ssh_project(uri: &str, saved_root: &Path) -> anyhow::Result<ProjectSource> {
    let mut project = SshProject::parse(uri)?;
    if project.path.as_os_str().is_empty() {
        project.path = saved_root.to_path_buf();
    }
    if project.path.as_os_str().is_empty() {
        return connect_ssh_project(uri);
    }
    let server_command = std::env::var("NECODER_REMOTE_SERVER_COMMAND")
        .unwrap_or_else(|_| "necoder-remote-server".to_string());
    let host = RemoteHost::lazy_ssh(&project, &server_command)?;
    let root = host.root().to_path_buf();
    Ok(ProjectSource::restored(host, root))
}

/// SSH project を接続して source にする。互換 server が無ければ bootstrap が自動配備する。
fn connect_ssh_project(uri: &str) -> anyhow::Result<ProjectSource> {
    let project = SshProject::parse(uri)?;
    let server_command = std::env::var("NECODER_REMOTE_SERVER_COMMAND")
        .unwrap_or_else(|_| "necoder-remote-server".to_string());
    let host = RemoteHost::connect_ssh(&project, &server_command)?;
    let root = host.root().to_path_buf();
    Ok(ProjectSource::new(host, root))
}

/// 起動時に開く窓 1 つ分の計画（プロジェクト列・復元タブ列・アクティブ・DB 上の窓 ID）。
struct WindowPlan {
    layout_payload: Option<String>,
    sources: Vec<ProjectSource>,
    open_files: Vec<RestoredTabs>,
    active: usize,
    /// None = 窓セッションを書かない（offscreen 撮影）。
    window_id: Option<String>,
}

/// コマンドライン引数（or DB の窓セッション）から起動時に開く窓を決める。
/// 引数あり = その 1 窓（新しい窓 ID。前回の窓は次の無引数起動まで DB に残る）。
/// 引数なし = 前回生存していた全窓（1 つも無ければ最後に閉じた 1 窓）。末尾が最後に触った窓。
fn resolve_windows(storage: Option<&storage::Storage>) -> Vec<WindowPlan> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has_explicit_args = !args.is_empty();
    let mut sources = Vec::new();
    let mut open_files: Vec<RestoredTabs> = Vec::new();

    for arg in args {
        if arg.starts_with("ssh://") {
            // path 付きは復元と同じ遅延接続（窓を先に出し、接続は背景で追いつく）。
            // path 無し（home）は root を知るために繋ぐしかない。
            match restore_ssh_project(&arg, Path::new("")) {
                Ok(source) => {
                    sources.push(source);
                    open_files.push(RestoredTabs::default());
                }
                Err(error) => eprintln!("Remote SSH 接続に失敗（スキップ）: {error:#}"),
            }
            continue;
        }
        let path = PathBuf::from(&arg);
        if path.is_file() {
            let file = paths::canonicalize(&path).unwrap_or(path);
            let parent = file
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."));
            sources.push(ProjectSource::local(parent));
            open_files.push(RestoredTabs::single(file));
        } else if path.is_dir() {
            sources.push(ProjectSource::local(
                paths::canonicalize(&path).unwrap_or(path),
            ));
            open_files.push(RestoredTabs::default());
        } else {
            eprintln!("見つからない（スキップ）: {arg}");
        }
    }

    // 引数無し → 前回の窓を全て復元（窓ごとに 1 行。主窓 = 最後に触った窓 = 末尾）
    if !has_explicit_args {
        let plans = storage.map(restored_window_plans).unwrap_or_default();
        if !plans.is_empty() {
            return plans;
        }
        // 最後の砦: カレントディレクトリ。offscreen QA はここへ直接落とし、ユーザー状態を読まない。
        return vec![current_directory_plan()];
    }
    vec![WindowPlan {
        layout_payload: None,
        sources,
        open_files,
        active: 0,
        window_id: Some(workspace::new_window_session_id()),
    }]
}

/// DB の窓セッション（前回生存していた全窓・無ければ最後に閉じた 1 窓）を開く計画にする。
/// 起動時の無引数と、Dock から開き直す時（窓が 1 つも無い）の共通。
fn restored_window_plans(storage: &storage::Storage) -> Vec<WindowPlan> {
    let mut plans = Vec::new();
    let rows = match storage.claim_window_sessions() {
        Ok(rows) => rows,
        Err(error) => {
            eprintln!("前回の窓セッションを読めない: {error:#}");
            Vec::new()
        }
    };
    for (window_id, payload) in rows {
        let plan = workspace::decode_window_session(&payload).and_then(
            |(saved_projects, saved_active)| {
                restore_window_plan(saved_projects, saved_active, window_id.clone()).map(
                    |mut plan| {
                        plan.layout_payload = Some(payload.clone());
                        plan
                    },
                )
            },
        );
        match plan {
            Some(plan) => plans.push(plan),
            None => {
                // 中身が壊れている / 全プロジェクトが開けない → 閉じ扱いにして次回は出さない。
                eprintln!("前回の窓を復元できない（閉じ扱い）: {window_id}");
                if let Err(error) = storage.mark_window_session_closed(&window_id) {
                    eprintln!("窓セッションに閉じ印を付けられない: {error:#}");
                }
            }
        }
    }
    plans
}

/// カレントディレクトリを開く 1 窓（復元できる窓が無い時の最後の砦）。
///
/// ただし**プロジェクトになり得ない場所は開かない**（[`opens_as_project`]）。Finder / Dock から起動すると
/// カレントディレクトリは `/`、Windows のスタートメニューから起動するとインストール先で、初回はそれが
/// プロジェクトとして開いていた。その時はフォルダの無い窓で始め、初回の案内の ③ で選んでもらう。
fn current_directory_plan() -> WindowPlan {
    let mut sources = Vec::new();
    let mut open_files = Vec::new();
    let home = paths::home_dir();
    let executable_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    if let Ok(cwd) = std::env::current_dir() {
        if opens_as_project(&cwd, home.as_deref(), executable_dir.as_deref()) {
            sources.push(ProjectSource::local(cwd));
            open_files.push(RestoredTabs::default());
        }
    }
    WindowPlan {
        layout_payload: None,
        sources,
        open_files,
        active: 0,
        window_id: Some(workspace::new_window_session_id()),
    }
}

/// 引数なしの起動でカレントディレクトリをプロジェクトとして開いてよいか。ファイルシステムの根
/// （`/`・`C:\`）・ホーム・necoder の実行ファイルの置き場（.app の中・インストール先）は開かない。
fn opens_as_project(cwd: &Path, home: Option<&Path>, executable_dir: Option<&Path>) -> bool {
    if cwd.parent().is_none() {
        return false;
    }
    let same = |other: Option<&Path>| {
        other.is_some_and(|other| {
            paths::canonicalize_or_keep(other) == paths::canonicalize_or_keep(cwd)
        })
    };
    !same(home) && !same(executable_dir)
}

/// DB の 1 行（窓セッション）を開ける形へ。SSH は接続し、失敗したプロジェクトは飛ばす。
/// 1 つも開けなければ None。
fn restore_window_plan(
    saved_projects: Vec<workspace::SavedProject>,
    saved_active: usize,
    window_id: String,
) -> Option<WindowPlan> {
    let mut sources = Vec::new();
    let mut open_files = Vec::new();
    let mut active = 0;
    for (saved_index, saved) in saved_projects.into_iter().enumerate() {
        let source = match saved.remote_uri.as_deref() {
            // 復元は繋がずに開く（窓が出るまでネットワークを待たない・2026-09-06）。
            Some(uri) => restore_ssh_project(uri, &saved.root),
            // local は往復が無いので従来どおり開く（gitignore もその場で読む）。
            None => Ok(ProjectSource::local(saved.root)),
        };
        match source {
            Ok(source) => {
                if saved_index == saved_active {
                    active = sources.len();
                }
                sources.push(source);
                open_files.push(RestoredTabs {
                    files: saved.open_files,
                    active: saved.active_file,
                    pinned: saved.pinned_files,
                });
            }
            Err(error) => eprintln!("前回の Remote SSH 接続を復元できない: {error:#}"),
        }
    }
    if sources.is_empty() {
        return None;
    }
    Some(WindowPlan {
        layout_payload: None,
        sources,
        open_files,
        active,
        window_id: Some(window_id),
    })
}

/// ユーザー keymap.json を読み込んで bind する（存在しなければ何もしない）。
/// 既定 keymap の後に呼ぶ＝後勝ちで上書きできる。壊れた項目は keymap_core が skip して警告する。
fn load_user_keymap(path: &Path, cx: &mut App) {
    let Ok(json) = std::fs::read_to_string(path) else {
        return;
    };
    match keymap_core::load_bindings(&json, cx) {
        Ok(bindings) => {
            if !bindings.is_empty() {
                println!(
                    "ユーザー keymap を適用: {}（{} 束）",
                    path.display(),
                    bindings.len()
                );
                cx.bind_keys(bindings);
            }
        }
        Err(error) => eprintln!("ユーザー keymap の読込に失敗（既定で継続）: {error:#}"),
    }
}

/// 既定 keymap を bind する（起動時と、keymap.json を読み直す時）。
fn bind_default_keymap(cx: &mut App) {
    match keymap_core::load_bindings(
        &keymap_core::default_keymap_json(keymap_core::KeymapPlatform::current()),
        cx,
    ) {
        Ok(bindings) => cx.bind_keys(bindings),
        Err(error) => eprintln!("keymap のロードに失敗: {error:#}"),
    }
}

/// ユーザー keymap.json の live reload（保存したら即キーが差し替わる・M10-13）。
/// **読み直す時は束を全部捨ててから既定 → ユーザーの順に張り直す**（O27）。上から bind し直すだけだと、
/// keymap.json から消した束（と、キー割り当ての画面で「戻す」を押した束）が再起動まで残っていた。
fn watch_user_keymap(path: PathBuf, cx: &mut App) {
    let Some(parent) = path.parent().map(Path::to_path_buf) else {
        return;
    };
    // 初回起動では設定ディレクトリがまだ無い。無いパスを watch すると
    // 「Input watch path is neither a file nor a directory」で落ちる（2026-08-22・Windows 実機で確認）。
    // mac では既存ユーザーのディレクトリが在るので表に出ていなかっただけで、
    // まっさらな環境なら 3 プラットフォームとも起きる。
    if let Err(error) = std::fs::create_dir_all(&parent) {
        eprintln!(
            "設定ディレクトリを作れない（keymap の監視を諦める）: {} — {error}",
            parent.display()
        );
        return;
    }
    let (sender, mut receiver) = futures::channel::mpsc::unbounded::<()>();
    let target = path.clone();
    // keymap.json はローカル設定ディレクトリ。local host で監視する。
    let local_host = host::LocalHost::shared();
    let watch = project::watch_root(&local_host, &parent, move |paths| {
        if paths.iter().any(|changed| changed == &target) {
            let _ = sender.unbounded_send(());
        }
    });
    let watch = match watch {
        Ok(watch) => watch,
        Err(error) => {
            eprintln!("keymap の監視を開始できない: {error:#}");
            return;
        }
    };
    cx.spawn(async move |cx| {
        use futures::StreamExt as _;
        let _keep_alive = watch; // drop で監視停止（アプリ終了まで保持）
        while receiver.next().await.is_some() {
            // 連続保存を 200ms 合流。
            cx.background_executor()
                .timer(std::time::Duration::from_millis(200))
                .await;
            while receiver.try_recv().is_ok() {}
            let path = path.clone();
            cx.update(|cx| {
                cx.clear_key_bindings();
                bind_default_keymap(cx);
                load_user_keymap(&path, cx);
                // メニューのキー表記は set_menus 時のスナップショット → 再設定で追従。
                cx.set_menus(menus::app_menus());
            });
        }
    })
    .detach();
}

/// 同梱フォントを読み込む。UI = IBM Plex Sans JP、コード = Guguru Sans Code（Google Sans Code +
/// IBM Plex Sans JP の等幅）。どちらも SIL OFL（`assets/fonts/` 参照）。バイナリに埋め込む（`include_bytes!`）。
fn load_fonts(cx: &App) {
    use std::borrow::Cow;
    let fonts: Vec<Cow<'static, [u8]>> = vec![
        Cow::Borrowed(include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/fonts/IBMPlexSansJP-Regular.ttf"
        ))),
        Cow::Borrowed(include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/fonts/IBMPlexSansJP-SemiBold.ttf"
        ))),
        Cow::Borrowed(include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/fonts/GuguruSansCode-Regular.ttf"
        ))),
        Cow::Borrowed(include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/fonts/GuguruSansCode-Bold.ttf"
        ))),
    ];
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        eprintln!("フォント読み込みに失敗（既定フォントで継続）: {error}");
    }
}

/// レール等のアイコン SVG（Lucide・ISC ライセンス）をバイナリに埋め込んで gpui の `svg()` に供給する。
/// `svg().path("icons/…")` がここを引く。単色マスクとして描かれ `text_color` で着色される。
struct Assets;

impl gpui::AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        macro_rules! icon {
            ($name:literal) => {
                include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/icons/", $name))
                    .as_slice()
            };
        }
        let bytes: &'static [u8] = match path {
            // アプリアイコン（About モーダル用・.icns の元画像。角丸マスク済み）。
            "icon/necoder.png" => include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/assets/icon/necoder.png"
            ))
            .as_slice(),
            "icons/panel-left.svg" => icon!("panel-left.svg"),
            "icons/search.svg" => icon!("search.svg"),
            "icons/git-branch.svg" => icon!("git-branch.svg"),
            "icons/sparkles.svg" => icon!("sparkles.svg"),
            "icons/square-terminal.svg" => icon!("square-terminal.svg"),
            "icons/folder-plus.svg" => icon!("folder-plus.svg"),
            "icons/folder-tree.svg" => icon!("folder-tree.svg"),
            "icons/settings.svg" => icon!("settings.svg"),
            "icons/square-check.svg" => icon!("square-check.svg"),
            "icons/server.svg" => icon!("server.svg"),
            "icons/list.svg" => icon!("list.svg"),
            "icons/columns-2.svg" => icon!("columns-2.svg"),
            "icons/columns-3.svg" => icon!("columns-3.svg"),
            "icons/layout-grid.svg" => icon!("layout-grid.svg"),
            "icons/message-square.svg" => icon!("message-square.svg"),
            "icons/inbox.svg" => icon!("inbox.svg"),
            "icons/maximize.svg" => icon!("maximize.svg"),
            "icons/minimize.svg" => icon!("minimize.svg"),
            "icons/fold-vertical.svg" => icon!("fold-vertical.svg"),
            "icons/trash-2.svg" => icon!("trash-2.svg"),
            "icons/arrow-down-to-line.svg" => icon!("arrow-down-to-line.svg"),
            "icons/bell.svg" => icon!("bell.svg"),
            "icons/bell-off.svg" => icon!("bell-off.svg"),
            "icons/eye.svg" => icon!("eye.svg"),
            // ピン留めしたタブ（× の代わり・O26）。
            "icons/pin.svg" => icon!("pin.svg"),
            // エクスプローラの手動更新（ヘッダ右端）・Web タブの再読込。
            "icons/refresh-cw.svg" => icon!("refresh-cw.svg"),
            // 設定 › 外観の色の個別変更（開閉・ピッカーを閉じる）。
            "icons/chevron-right.svg" => icon!("chevron-right.svg"),
            "icons/chevron-down.svg" => icon!("chevron-down.svg"),
            "icons/x.svg" => icon!("x.svg"),
            // Web タブのツールバー（戻る / 進む / DevTools / 既定のブラウザで開く）。
            "icons/arrow-left.svg" => icon!("arrow-left.svg"),
            "icons/arrow-right.svg" => icon!("arrow-right.svg"),
            "icons/code-xml.svg" => icon!("code-xml.svg"),
            "icons/external-link.svg" => icon!("external-link.svg"),
            // Web タブの Design（要素を選んで AI に渡す）。
            "icons/mouse-pointer-click.svg" => icon!("mouse-pointer-click.svg"),
            // statusbar の診断件数（エラー / 警告）。
            "icons/circle-x.svg" => icon!("circle-x.svg"),
            "icons/triangle-alert.svg" => icon!("triangle-alert.svg"),
            // AI エージェントのブランドロゴ（Simple Icons・CC0・設定画面の識別用）。
            "icons/brand-claude.svg" => icon!("brand-claude.svg"),
            "icons/brand-copilot.svg" => icon!("brand-copilot.svg"),
            "icons/brand-qwen.svg" => icon!("brand-qwen.svg"),
            "icons/brand-opencode.svg" => icon!("brand-opencode.svg"),
            "icons/brand-kimi.svg" => icon!("brand-kimi.svg"),
            // コネクタのサービス（Simple Icons・CC0・設定「コネクタ」）。
            "icons/brand-gmail.svg" => icon!("brand-gmail.svg"),
            "icons/brand-googlecalendar.svg" => icon!("brand-googlecalendar.svg"),
            "icons/brand-googledrive.svg" => icon!("brand-googledrive.svg"),
            "icons/brand-supabase.svg" => icon!("brand-supabase.svg"),
            "icons/brand-figma.svg" => icon!("brand-figma.svg"),
            "icons/brand-stripe.svg" => icon!("brand-stripe.svg"),
            "icons/brand-drawio.svg" => icon!("brand-drawio.svg"),
            // ファイルタイプ別アイコン。言語ロゴ = Simple Icons（CC0）、フォルダ/汎用 = Lucide（ISC）。
            // すべて単色マスクとして描き、色は `file_type_color` で薄く付ける（形で見分ける・色は識別に集約）。
            "icons/file-rust.svg" => icon!("file-rust.svg"),
            "icons/file-javascript.svg" => icon!("file-javascript.svg"),
            "icons/file-typescript.svg" => icon!("file-typescript.svg"),
            "icons/file-tsx.svg" => icon!("file-tsx.svg"),
            "icons/file-python.svg" => icon!("file-python.svg"),
            "icons/file-go.svg" => icon!("file-go.svg"),
            "icons/file-json.svg" => icon!("file-json.svg"),
            "icons/file-yaml.svg" => icon!("file-yaml.svg"),
            "icons/file-toml.svg" => icon!("file-toml.svg"),
            "icons/file-html.svg" => icon!("file-html.svg"),
            "icons/file-css.svg" => icon!("file-css.svg"),
            "icons/file-markdown.svg" => icon!("file-markdown.svg"),
            "icons/file-shell.svg" => icon!("file-shell.svg"),
            "icons/file-c.svg" => icon!("file-c.svg"),
            "icons/file-cpp.svg" => icon!("file-cpp.svg"),
            "icons/file-git.svg" => icon!("file-git.svg"),
            "icons/file-docker.svg" => icon!("file-docker.svg"),
            "icons/file-text.svg" => icon!("file-text.svg"),
            "icons/file-image.svg" => icon!("file-image.svg"),
            "icons/file-generic.svg" => icon!("file-generic.svg"),
            "icons/folder.svg" => icon!("folder.svg"),
            "icons/folder-open.svg" => icon!("folder-open.svg"),
            _ => return Ok(None),
        };
        Ok(Some(std::borrow::Cow::Borrowed(bytes)))
    }

    fn list(&self, _path: &str) -> anyhow::Result<Vec<gpui::SharedString>> {
        Ok(Vec::new())
    }
}

/// `necoder config <get|set|list> …` サブコマンド。設定を CLI から読み書きする（settings.json が真実）。
/// 書き込みは即 settings.json に反映＝**起動中のアプリは watcher で live 適用**、次回起動でも効く。
/// CLI を処理したら true（GUI を開かず終了）。設定の「書き手」の一つ（UI トグル / MCP と同じ経路）。
fn run_config_cli() -> bool {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) != Some("config") {
        return false;
    }
    let user_path = settings_core::user_settings_path();
    match args.get(1).map(String::as_str) {
        Some("list") => {
            let store = settings_core::SettingsStore::load(user_path.as_deref(), None);
            match serde_json::to_string_pretty(store.merged()) {
                Ok(text) => println!("{text}"),
                Err(error) => eprintln!("設定の表示に失敗: {error}"),
            }
        }
        Some("get") => match args.get(2) {
            Some(key) => {
                let store = settings_core::SettingsStore::load(user_path.as_deref(), None);
                match store.merged().get(key) {
                    Some(value) => println!("{value}"),
                    None => eprintln!("キーが無い: {key}"),
                }
            }
            None => eprintln!("使い方: necoder config get <key>"),
        },
        Some("set") => match (args.get(2), args.get(3), user_path) {
            (Some(key), Some(raw), Some(path)) => {
                // 値は JSON として解釈（true/false/数値/"文字列"/配列）。失敗時は文字列扱い。
                let value = serde_json::from_str(raw)
                    .unwrap_or_else(|_| serde_json::Value::String(raw.clone()));
                match settings_core::persist_user_value(&path, key, value) {
                    Ok(()) => println!("set {key} = {raw}"),
                    Err(error) => eprintln!("保存に失敗: {error:#}"),
                }
            }
            _ => eprintln!("使い方: necoder config set <key> <value>"),
        },
        _ => eprintln!("使い方: necoder config <list | get <key> | set <key> <value>>"),
    }
    true
}

/// 管制 IPC（`~/.necoder/gui.sock` / Windows は名前付きパイプ）を**窓ごとに 1 回**起こす。
///
/// `ne` CLI・MCP・Remote PWA（QR）が「起動中の GUI」を見つける唯一の口。先に bind した窓が
/// owner になり、残りは control_ipc の周期リトライで待機する。
///
/// **開発用 probe 群（`#[cfg(debug_assertions)]` ブロック）の中に置かないこと。** 中にあった
/// 間、出荷ビルドは socket を一度も張らず、`ne` は LaunchServices 経由に落ち、Remote の QR は
/// 「necoder が起動していない」で失敗し続けた（v0.1.14 で発覚・2026-09-11）。
fn start_control_ipc_for_window(window: &mut gpui::Window, cx: &mut gpui::Context<Workspace>) {
    let Some(handle) = window.window_handle().downcast::<Workspace>() else {
        return;
    };
    // 窓の構築直後は update が届かないことがある。1 回で諦めるとこの窓の寿命ぶん IPC が
    // 立たないので、数回だけ待って張り直す。
    cx.spawn(async move |_workspace, cx| {
        for attempt in 1..=10 {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(500))
                .await;
            match handle.update(cx, |workspace, _window, cx| workspace.start_control_ipc(cx)) {
                Ok(()) => return,
                Err(error) if attempt == 10 => eprintln!("管制 IPC を開始できない: {error}"),
                Err(_) => {}
            }
        }
    })
    .detach();
}

/// theme 名を解決（組み込み → 設定フォルダ themes/ のユーザーテーマ → dark）。
/// 開発用: NECODER_THEME=<名> で設定を上書き（撮影確認・非破壊）。
fn resolve_theme(cx: &App) -> theme_core::Theme {
    let themes_dir = settings::user_themes_dir(cx);
    let theme_name = std::env::var("NECODER_THEME").unwrap_or_else(|_| settings::get(cx).theme);
    // 色の上書き（theme_overrides）は Workspace が当てる（上書き前のテーマも持つため）。
    theme_core::resolve(&theme_name, themes_dir.as_deref())
}

/// 窓の既定の大きさ 1280×800。スクショ検証で縦長パネル全体を写したいときは
/// `NECODER_WINDOW_SIZE=1280x1500` で上書きできる（開発補助・env 未指定なら不変）。
fn default_window_size() -> gpui::Size<gpui::Pixels> {
    std::env::var("NECODER_WINDOW_SIZE")
        .ok()
        .and_then(|spec| {
            let (width, height) = spec.split_once('x')?;
            Some(size(
                px(width.trim().parse().ok()?),
                px(height.trim().parse().ok()?),
            ))
        })
        .unwrap_or_else(|| size(px(1280.0), px(800.0)))
}

/// 計画どおりに窓を開く（起動時と、Dock から開き直す時の共通）。2 窓目以降は少しずつずらして重ね、
/// 末尾（主窓 = 最後に触った窓）を最後に開いて前面にする。開けた主窓を返す。
fn open_planned_windows(
    plans: Vec<WindowPlan>,
    storage: Option<storage::Storage>,
    theme: theme_core::Theme,
    cx: &mut App,
) -> Option<gpui::WindowHandle<Workspace>> {
    let bounds = Bounds::centered(None, default_window_size(), cx);
    let mut primary_window = None;
    for (index, plan) in plans.into_iter().enumerate() {
        let offset = px(28.0 * index as f32);
        let plan_bounds = Bounds::new(bounds.origin + point(offset, offset), bounds.size);
        // Some の外枠は「DB を開く判断は main で完了済み」。storage=None のとき Workspace 側で
        // 二度目の open をせず、同じ排他ロックエラーを重ねない。
        let persistence = Some(WindowPersistence {
            window_id: storage.as_ref().and(plan.window_id.clone()),
            storage: storage.clone(),
        });
        let build_theme = theme.clone();
        let build_sources = plan.sources;
        let build_active = plan.active;
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(plan_bounds)),
                // 自前 titlebar（UI-SPEC §3）を描くため既定のシステム titlebar を隠す。
                // 信号機は残し、38px の titlebar 内に収まる位置へ寄せる。
                titlebar: Some(TitlebarOptions {
                    title: Some("necoder".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(13.0), px(13.0))),
                }),
                // mac は自前ドラッグのため false・Windows は OS のドラッグのため true（定数の doc 参照）。
                is_movable: workspace::WINDOW_IS_MOVABLE,
                // Linux は OS の titlebar を外して自前で描く（client_decorations.rs）。
                window_decorations: workspace::WINDOW_DECORATIONS,
                window_background: workspace::WINDOW_BACKGROUND,
                // Linux のドックの名前とアイコン（desktop_entry.rs の .desktop と突き合わせる）。
                app_id: workspace::window_app_id(),
                ..Default::default()
            },
            move |window, cx| {
                workspace::identify_window(window);
                // 窓を閉じる時の関所（最後の窓の確認・O4）と、閉じたら DB の自分の行に閉じ印。
                if let Some(persistence) = &persistence {
                    workspace::install_window_close_hook(window, cx, persistence);
                }
                cx.new(|cx| {
                    Workspace::new_sources_with_active(
                        build_sources,
                        build_active,
                        build_theme,
                        persistence,
                        cx,
                    )
                })
            },
        );
        let handle = match opened {
            Ok(handle) => handle,
            Err(error) => {
                eprintln!("ウィンドウを開けない: {error}");
                continue;
            }
        };
        if let Err(error) = handle.update(cx, |workspace, window, cx| {
            workspace.restore_open_file(&plan.open_files, window, cx);
            if let Some(payload) = &plan.layout_payload {
                workspace.restore_window_state(payload, cx);
            }
            workspace.check_hot_exit_restore(cx);
            let focus = workspace.focus_handle(cx);
            window.focus(&focus, cx);
            start_control_ipc_for_window(window, cx);
        }) {
            eprintln!("初期化に失敗: {error}");
        }
        primary_window = Some(handle);
    }
    primary_window
}

/// LaunchServices が送る file URL を OS のパスへ戻す（空白・日本語・# も復号する）。
fn external_url_paths(urls: &[String]) -> Vec<PathBuf> {
    urls.iter()
        .filter_map(|raw| url::Url::parse(raw).ok())
        .filter(|parsed| parsed.scheme() == "file")
        .filter_map(|parsed| parsed.to_file_path().ok())
        .collect()
}

/// Dock のアイコンを押した（macOS の reopen。GPUI は**見えている窓が無い時だけ**ここへ来る）。
/// 窓が 1 つも無ければ前回の窓を開き直し（無引数の起動と同じ復元）、隠れている・最小化している
/// だけならそれを前に戻す。「隠して動かし続ける」（O4）の戻り道でもある。
fn reopen_windows(cx: &mut App) {
    let front = cx
        .window_stack()
        .unwrap_or_else(|| cx.windows())
        .into_iter()
        .find_map(|window| window.downcast::<Workspace>());
    if let Some(window) = front {
        cx.activate(true);
        if let Err(error) = window.update(cx, |_, window, _| window.activate_window()) {
            eprintln!("窓を前に戻せない: {error:#}");
        }
        return;
    }
    let storage = cx
        .try_global::<workspace::AppStorage>()
        .and_then(|global| global.0.clone());
    let mut plans = storage
        .as_ref()
        .map(restored_window_plans)
        .unwrap_or_default();
    if plans.is_empty() {
        plans.push(current_directory_plan());
    }
    let theme = resolve_theme(cx);
    if open_planned_windows(plans, storage, theme, cx).is_none() {
        eprintln!("Dock から窓を開き直せない");
    }
    cx.activate(true);
}

fn main() {
    // Windows の GUI サブシステムでも、端末から叩いた CLI の出力が端末に出るように（console.rs）。
    // 何より先に: 以降の出力（askpass の答えを除く）が全部ここに依る。
    console::attach_parent_console();
    // `ssh` が askpass として起こした自分自身なら、GUI にも log にも触れずに答えだけ返す
    // （stdout は答え専用。redirect_output_for_gui_launch より**前**でなければならない）。
    if askpass::run() {
        return;
    }
    // 旧ブランド Shirushi の置き場からデータを引き取る（改名 2026-08-22・DECISIONS §8）。
    // logging が `…/necoder/logs/` を作る**前**に動かす必要があるので、ここが本当の先頭。
    workspace::migrate_legacy_brand_data();
    // Finder/Dock 起動は stderr が /dev/null に落ちる — 最初にログファイルへ付け替える
    // （panic hook より前 = クラッシュのバックトレースも同じログに残る）。ターミナル/パイプ/
    // MCP の stdio は素通し（workspace::logging 参照）。
    workspace::redirect_output_for_gui_launch();
    // Finder/Dock 起動は PATH も launchd 既定の 4 つだけ = nvm の node も ~/.local/bin の CLI も
    // 見えない（ACP エージェントは `#!/usr/bin/env node` なので node 不在＝即死する）。
    // ログインシェルの PATH をここで取り込む。窓が開く前＝まだシングルスレッドのうちに済ませる。
    workspace::inherit_login_shell_path();
    // 設定の「インストール」で necoder が自分で入れた Node.js / エージェントの CLI の置き場を PATH の
    // 末尾へ（パソコンに入っている物が先）。後で入れても見つかるよう、無くても今のうちに足す。
    host::append_toolchain_to_path();
    // panic hook（M13 公開準備）: どのスレッドで落ちてもクラッシュログを書き、次回起動で
    // statusbar チップ → バグ報告 Issue に繋ぐ。GPUI 起動前・最初に仕込む。
    workspace::install_panic_hook();
    // 開発用: NECODER_PANIC_PROBE=1 で起動 1.5s 後に背景スレッドを panic させる
    // （hook → crashes/ ログ + pending マーカー → 次回起動チップ、の E2E 検証）。
    #[cfg(debug_assertions)]
    if std::env::var_os("NECODER_PANIC_PROBE").is_some() {
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            panic!("NECODER_PANIC_PROBE: クラッシュフック検証用の意図的 panic");
        });
    }
    // GUI を開く前に CLI サブコマンドを処理（`necoder config …` / `necoder mcp …`）。
    if run_config_cli() {
        return;
    }
    if fleet::run_cli() {
        return;
    }
    if skills::run_cli() {
        return;
    }
    if terminal::run_cli() {
        return;
    }
    // `ne` シム経由の open / シムの設置・削除（cli.rs）。
    if cli::run() {
        return;
    }
    // MCP サーバ（AI エージェントがプロジェクトを操作する口）。stdio を占有するので GUI は開かない。
    if mcp::run() {
        return;
    }
    // 単一インスタンスの防波堤: 生きた GUI が居れば argv を IPC で渡して即終了（Dock に
    // アイコンが増えない・Turso 排他ロックの保険）。`open -n` 直叩きや旧 `ne` シム経由など、
    // 二重起動になる残りの入口をここで畳む（dev ビルドと ssh:// 起動は対象外・cli.rs 参照）。
    if cli::forward_launch_to_running_gui() {
        return;
    }
    let startup = Instant::now();
    // 起動の内訳（`NECODER_STARTUP_LOG=1`）。`startup_ms` の 1 数字だけでは
    // **どの段が重いか**が分からない。2026-08-23 に Windows の起動が mac の ~2.4 倍
    // （523ms vs ~215ms）だったので、段ごとの累積経過を刻めるようにした。
    fn stage(startup: &Instant, name: &str) {
        if std::env::var_os("NECODER_STARTUP_LOG").is_some() {
            println!(
                "startup_stage {name}={:.1}",
                startup.elapsed().as_secs_f64() * 1000.0
            );
        }
    }
    // Finder/Dock「このアプリケーションで開く」等で届く file:// URL（mac は application:openURLs:）。
    // コールバックは Application 側にしか生えておらず cx も持たないため、run の**前**に登録して
    // チャネル →（run 内の）前景 spawn で窓へ届ける（CFBundleDocumentTypes とセット・M13）。
    let (open_urls_tx, open_urls_rx) = futures::channel::mpsc::unbounded::<Vec<String>>();
    // macOS の Dock / AppleScript の「終了」は Quit アクションを通らない。⌘Q と同じ確認（O4）へ
    // 回すフックを、アプリのデリゲートが作られる run の**前**に仕込む。他の OS には同じ経路が
    // 無いので、送り口は閉じて受け手のループをすぐ終わらせる。
    let (quit_requests_tx, quit_requests) = futures::channel::mpsc::unbounded::<()>();
    #[cfg(target_os = "macos")]
    quit_hook::install(quit_requests_tx);
    #[cfg(not(target_os = "macos"))]
    drop(quit_requests_tx);
    let app = application().with_assets(Assets);
    app.on_open_urls(move |urls| {
        let _ = open_urls_tx.unbounded_send(urls);
    });
    // Dock のアイコン（見えている窓が無い時）: 窓を開き直す / 隠した窓を戻す。
    app.on_reopen(reopen_windows);
    app.run(move |cx: &mut App| {
        // ここまでに GPUI のプラットフォーム初期化（Windows は DirectX デバイス + DirectWrite）が済んでいる。
        stage(&startup, "app_run_entered");
        load_fonts(cx);
        stage(&startup, "fonts_loaded");
        i18n::init_from_os_locale();

        // Offscreen QA はユーザーの通常セッションを汚さない: 窓セッションを読まず・書かない。
        let screenshot_mode =
            cfg!(feature = "screenshot") && std::env::var_os("NECODER_SCREENSHOT").is_some();
        // ローカル DB（窓セッション・hot exit・スレッド）。1 本を全窓で共有する。
        // 撮影は DB 自体を開かない。Turso のプロセス排他 lock を dogfood 本体と奪い合わないため。
        // ただし `NECODER_HOME` で根ごと隔離した撮影は別の DB を見るので、開いてよい（永続化を含む
        // 機能 — Chat の一覧・再開 — を offscreen で検証できる）。
        let storage = if screenshot_mode && std::env::var_os("NECODER_HOME").is_none() {
            None
        } else {
            workspace::open_default_storage()
        };
        stage(&startup, "storage_opened");
        let mut plans = resolve_windows(storage.as_ref());
        if screenshot_mode {
            for plan in &mut plans {
                plan.window_id = None;
            }
        }
        // 主窓 = 末尾（最後に触った窓）。最後に開いて前面にし、project 設定と開発プローブの対象にする。
        let sources = plans
            .last()
            .map(|primary| primary.sources.clone())
            .unwrap_or_default();
        // 開発用プローブ（NECODER_OPEN_TABS）の起点。release では使わない。
        #[cfg(debug_assertions)]
        let active_project = plans.last().map(|primary| primary.active).unwrap_or(0);
        stage(&startup, "projects_resolved");
        // ここから先は「窓が在るスレッド」。以後 remote host への blocking request がこの
        // スレッドから飛んだら host 側が捕まえる（debug は panic・release は警告）。
        //
        // 登録がこの位置なのは、`resolve_windows` の `ssh://host/`（path 無し = home）だけは
        // root を知るために同期で繋ぐから＝まだ窓が無く、固まる UI が存在しない。
        host::mark_main_thread();

        // 設定（default → user → project）を **反応的 global** に載せてファイル監視を開始する。
        // 以後 UI トグル / CLI / MCP / 手編集はすべてこの 1 つの store を更新し、live で波及する。
        let local_settings_root = sources
            .first()
            .filter(|source| !source.is_remote())
            .map(|source| source.root().to_path_buf());
        settings::init(settings_core::user_settings_path(), local_settings_root, cx);
        // 接続の API キーは OS のキーチェーン（issue #38 H3）。テストはメモリの置き場のまま。
        settings::install_os_keychain(cx);
        stage(&startup, "settings_ready");
        // OS 通知（O12）の身元。Windows の通知は AppUserModelID が無いと出ない（mac は bundle ID
        // が身元なので何もしない・Linux は表示名だけ使う）。bundle-mac.sh の CFBundleIdentifier と揃える。
        cx.set_app_identity(workspace::APP_ID, "necoder");
        // Linux のドック・Alt+Tab に名前とアイコンを出す（.desktop とアイコンを裏で最新にする）。
        #[cfg(target_os = "linux")]
        desktop_entry::install_in_background();
        // 通知を押した時の行き先と、Dock の要対応バッジの数え直し（O12）。
        workspace::install_agent_notifications(cx);
        // エージェントが作業している間はスリープさせない（O13・設定 `keep_awake`）。
        workspace::install_keep_awake(cx);
        // ターミナルの文字の大きさ・フォント・scrollback・カーソル・シェル（O25・設定 `terminal_*`）。
        workspace::install_terminal_settings(cx);
        // UI とコードの書体（O27・設定 `ui_font_family` / `code_font_family`）。
        workspace::install_font_settings(cx);
        let settings = settings::get(cx);
        if let Some(locale) = &settings.locale {
            i18n::set_locale(locale);
        }
        // 設定画面・CLI・手編集で表示言語を変えたら、その場で切り替える（O27）。
        settings::follow_locale(cx);
        let theme = resolve_theme(cx);

        bind_default_keymap(cx);
        // ユーザー keymap（~/Library/Application Support/necoder/keymap.json・M10-13）。
        // 既定の**後**に bind ＝ 同じキーはユーザー側が勝つ。ファイル監視で live reload。
        let user_keymap_path = settings_core::user_settings_path()
            .as_deref()
            .and_then(Path::parent)
            .map(|dir| dir.join("keymap.json"));
        if let Some(keymap_path) = user_keymap_path {
            load_user_keymap(&keymap_path, cx);
            watch_user_keymap(keymap_path, cx);
        }
        // macOS ネイティブメニューバー + Dock メニュー（M13）。キー表記は keymap のスナップ
        // ショットから解決されるため、keymap の bind（既定 + ユーザー）より**後**に設定する。
        cx.set_menus(menus::app_menus());
        cx.set_dock_menu(menus::dock_menu());
        // 開発用: NECODER_MENU_PROBE=1 で OS へ登録したメニューバーを読み戻して表示
        // （mac 実装は setMainMenu_ と同時に owned copy を保持 = 登録済みの機械的証拠）。
        #[cfg(debug_assertions)]
        if std::env::var_os("NECODER_MENU_PROBE").is_some() {
            match cx.get_menus() {
                Some(menus) => {
                    for menu in &menus {
                        println!("menu: {}（{} 項目）", menu.name, menu.items.len());
                    }
                }
                None => println!("menu: (未登録)"),
            }
        }
        // 窓を経由せずに DB を引く口（窓が 1 つも無い時の ⌘Q・Dock からの開き直し）。
        cx.set_global(workspace::AppStorage(storage.clone()));

        stage(&startup, "before_open_window");
        let Some(window) = open_planned_windows(plans, storage.clone(), theme, cx) else {
            eprintln!("ウィンドウを 1 つも開けない");
            return;
        };

        // ⌘Q・メニューの「終了」。動いているエージェントや端末があれば確認し、無ければ即終了する
        // （`workspace::request_quit`）。終了の後始末（hot exit の破棄・窓セッションの整理）は
        // `workspace::quit_now` が持つ。
        // 終了はアクションの dispatch 中（前面の窓を update 中）に届くので、その窓を読めるよう
        // 一度抜けてから判断する（抜けずに数えると前面の窓が数えられない）。
        cx.on_action(|_: &Quit, cx: &mut App| cx.defer(workspace::request_quit));
        // macOS の Dock / AppleScript の「終了」も同じ入口へ（main 冒頭で登録したフックから届く）。
        let mut quit_requests = quit_requests;
        cx.spawn(async move |cx| {
            use futures::StreamExt as _;
            while quit_requests.next().await.is_some() {
                cx.update(workspace::request_quit);
            }
        })
        .detach();

        #[cfg(debug_assertions)]
        {
            // 開発用: NECODER_OPEN_TABS=a.rs,b.rs,… でアクティブプロジェクトに複数タブを開く（複数タブ検証）。
            let extra_tabs = std::env::var("NECODER_OPEN_TABS").ok().map(|value| {
                let root = sources
                    .get(active_project)
                    .map(|source| source.root().to_path_buf())
                    .unwrap_or_else(|| PathBuf::from("."));
                value
                    .split(',')
                    .filter(|entry| !entry.is_empty())
                    .map(|entry| root.join(entry))
                    .collect::<Vec<_>>()
            });
            if let Err(error) = window.update(cx, |workspace, window, cx| {
                // 開発用: NECODER_NAMING_CONFIRM=1 で命名入力を 1s 後に Enter 確定する（ファイル生成の検証）。
                if std::env::var_os("NECODER_NAMING_CONFIRM").is_some() {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(1000))
                                .await;
                            let _ = handle.update(cx, |workspace, window, cx| {
                                workspace.debug_confirm_naming(window, cx);
                            });
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_RENAME_PROBE="row:col:newname" で rename を実行（既定 8s 後）。
                if let Ok(probe) = std::env::var("NECODER_RENAME_PROBE") {
                    let parts: Vec<&str> = probe.splitn(3, ':').collect();
                    if let [row, column, name] = parts[..] {
                        if let (Ok(row), Ok(column)) =
                            (row.parse::<usize>(), column.parse::<usize>())
                        {
                            let name = name.to_string();
                            if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                                let delay_ms = std::env::var("NECODER_TYPE_PROBE_DELAY_MS")
                                    .ok()
                                    .and_then(|value| value.parse::<u64>().ok())
                                    .unwrap_or(8000);
                                cx.spawn(async move |_workspace, cx| {
                                    cx.background_executor()
                                        .timer(std::time::Duration::from_millis(delay_ms))
                                        .await;
                                    let _ = handle.update(cx, |workspace, window, cx| {
                                        workspace.debug_rename_probe(row, column, name, window, cx);
                                    });
                                })
                                .detach();
                            }
                        }
                    }
                }
                // 開発用: NECODER_INLINE_PROBE="<指示>" で全選択 → ⌘I → 実行（2s 後・M12-8）。
                // NECODER_INLINE_ACCEPT=1 なら提案到着を待って適用+保存まで（受入の round trip）。
                if let Ok(instruction) = std::env::var("NECODER_INLINE_PROBE") {
                    if !instruction.trim().is_empty() {
                        let accept =
                            std::env::var("NECODER_INLINE_ACCEPT").is_ok_and(|value| value == "1");
                        if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                            cx.spawn(async move |_workspace, cx| {
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(2000))
                                    .await;
                                let _ = handle.update(cx, |workspace, window, cx| {
                                    workspace.debug_inline_probe(instruction, accept, window, cx);
                                });
                            })
                            .detach();
                        }
                    }
                }
                // 開発用: NECODER_SWITCHER_PROBE=<ms>[;<絞り込み>] で ⌘O スイッチャーを開く（M12-12 の
                // 描画検証。ACP_PROBE と併用すると実行中ドットも写る）。`;` の後ろは開いてから打つ文字
                // （選んだ行の行き先がレールで光るのを撮る・2026-10-01）。
                if let Ok(probe) = std::env::var("NECODER_SWITCHER_PROBE") {
                    let (delay, query) = match probe.split_once(';') {
                        Some((delay, query)) => (delay.to_string(), Some(query.to_string())),
                        None => (probe, None),
                    };
                    if let Ok(delay_ms) = delay.parse::<u64>() {
                        if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                            cx.spawn(async move |_workspace, cx| {
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(delay_ms))
                                    .await;
                                let _ = handle.update(cx, |workspace, window, cx| {
                                    workspace.debug_open_switcher(query.as_deref(), window, cx);
                                });
                            })
                            .detach();
                        }
                    }
                }
                // 開発用: NECODER_LAUNCHER_PROBE=<ms>[;<絞り込み>] でレールの「＋」ランチャーを開く
                // （入力欄と最近使った項目の絞り込みの描画検証）。`;` の後ろは入力欄に入れる文字。
                if let Ok(probe) = std::env::var("NECODER_LAUNCHER_PROBE") {
                    let (delay, query) = match probe.split_once(';') {
                        Some((delay, query)) => (delay.to_string(), Some(query.to_string())),
                        None => (probe, None),
                    };
                    if let Ok(delay_ms) = delay.parse::<u64>() {
                        if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                            cx.spawn(async move |_workspace, cx| {
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(delay_ms))
                                    .await;
                                let _ = handle.update(cx, |workspace, window, cx| {
                                    workspace.debug_open_launcher(query.as_deref(), window, cx);
                                });
                            })
                            .detach();
                        }
                    }
                }
                // 開発用: NECODER_FLASH_PROBE=<ms> でプロジェクト切替フラッシュを繰り返し表示する
                // （offscreen 撮影がどのタイミングでも掴めるよう <ms> 間隔でループ・描画検証専用）。
                if let Ok(interval) = std::env::var("NECODER_FLASH_PROBE") {
                    if let Ok(interval_ms) = interval.parse::<u64>() {
                        if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                            cx.spawn(async move |_workspace, cx| loop {
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(interval_ms))
                                    .await;
                                if handle
                                    .update(cx, |workspace, _window, cx| {
                                        workspace.debug_project_flash(cx);
                                    })
                                    .is_err()
                                {
                                    break;
                                }
                            })
                            .detach();
                        }
                    }
                }
                // 開発用: NECODER_SSH_PROBE=1 で SSH 入力バーを開く（2s 後・M13 の描画検証）。
                if std::env::var("NECODER_SSH_PROBE").is_ok_and(|value| value == "1") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(2000))
                                .await;
                            let _ = handle.update(cx, |workspace, window, cx| {
                                workspace.debug_open_ssh_input(window, cx);
                            });
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_ASKPASS_PROBE=1 で askpass 入力欄を開く（2s 後・描画検証）。
                // `hostkey` なら初めてのホストの確認。
                #[cfg(unix)]
                if let Some((attempt, host_key)) = std::env::var("NECODER_ASKPASS_PROBE")
                    .ok()
                    .and_then(|value| {
                        if value == "hostkey" {
                            return Some((1, true));
                        }
                        value.parse::<u32>().ok().map(|attempt| (attempt, false))
                    })
                    .filter(|(attempt, _)| *attempt >= 1)
                {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(2000))
                                .await;
                            let _ = handle.update(cx, |workspace, _window, cx| {
                                workspace.debug_open_askpass(attempt, host_key, cx);
                            });
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_SSH_HOST_PROBE=1 で SSH ホストピッカーを開く（2s 後・M13 の描画検証）。
                if std::env::var("NECODER_SSH_HOST_PROBE").is_ok_and(|value| value == "1") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(2000))
                                .await;
                            let _ = handle.update(cx, |workspace, window, cx| {
                                workspace.debug_open_ssh_host_picker(window, cx);
                            });
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_TAB_RENAME_PROBE=1 で Agent タブの改名モーダルを開く（2s 後・#4 の描画検証）。
                if std::env::var("NECODER_TAB_RENAME_PROBE").is_ok_and(|value| value == "1") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(2000))
                                .await;
                            let _ = handle.update(cx, |workspace, _window, cx| {
                                workspace.debug_tab_rename(cx);
                            });
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_TEAROFF_PROBE=1 で擬似 tear-off を直接駆動（2s 後・新窓生成の機械検証）。
                if std::env::var("NECODER_TEAROFF_PROBE").is_ok_and(|value| value == "1") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(2000))
                                .await;
                            let _ = handle.update(cx, |workspace, window, cx| {
                                workspace.debug_tear_off(window, cx);
                            });
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_ACTIVITY_PROBE=1 で各スレッドに状態を仕込む（2s 後・状態表示の描画検証・#）。
                if std::env::var("NECODER_ACTIVITY_PROBE").is_ok_and(|value| value == "1") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(2000))
                                .await;
                            let _ = handle.update(cx, |workspace, _window, cx| {
                                workspace.debug_set_activities(cx);
                            });
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_QUESTION_PROBE=<ms> で <ms> 後に Fleet を開き、スレッドへ質問を届ける
                // （O12: 質問待ちが要対応・トースト・statusbar に出るかの撮影）。
                if let Some(delay_ms) = std::env::var("NECODER_QUESTION_PROBE")
                    .ok()
                    .and_then(|value| value.parse::<u64>().ok())
                {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(delay_ms))
                                .await;
                            if let Err(error) = handle.update(cx, |workspace, window, cx| {
                                workspace.debug_question_probe(window, cx);
                            }) {
                                eprintln!("question probe: {error:#}");
                            }
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_QUIT_PROBE=<ms> で <ms> 後に ⌘Q と同じ入口を叩く（O4 の確認の撮影）。
                // 動いているものが無ければ本当に終了するので、NECODER_ACTIVITY_PROBE=1 と併用する。
                if let Some(delay_ms) = std::env::var("NECODER_QUIT_PROBE")
                    .ok()
                    .and_then(|value| value.parse::<u64>().ok())
                {
                    cx.spawn(async move |_workspace, cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(delay_ms))
                            .await;
                        cx.update(workspace::request_quit);
                    })
                    .detach();
                }
                // 開発用: NECODER_CONTROL_PROBE=1 で管制タブの受入シナリオ（5 擬似 TaskSpace・P3）を合成。
                if std::env::var("NECODER_CONTROL_PROBE").is_ok_and(|value| value == "1") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(2000))
                                .await;
                            let _ = handle.update(cx, |workspace, _window, cx| {
                                workspace.debug_seed_control(cx);
                            });
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_FLEET_PROBE=<menu|menu-armed|terminal|tall|close-all> で編隊の
                // 片付け UI / 下段ドックを駆動する（2026-07-27 の受入検証）。CONTROL_PROBE の後に流す。
                if let Ok(probe) = std::env::var("NECODER_FLEET_PROBE") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(2600))
                                .await;
                            let _ = handle.update(cx, |workspace, window, cx| {
                                workspace.debug_fleet_probe(&probe, window, cx);
                            });
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_WORKTREE_DELETE_PROBE=worktree|branch で削除確認ダイアログを出す。
                if let Ok(mode) = std::env::var("NECODER_WORKTREE_DELETE_PROBE") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(2600))
                                .await;
                            let _ = handle.update(cx, |workspace, window, cx| {
                                workspace.debug_worktree_delete(&mode, window, cx);
                            });
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_REVIEW_PROBE="open;wait:1500;expand" で変更レビューを駆動する
                // （`;` 区切りで順に実行。`wait:<ms>` はその場で待つ）。FLEET_PROBE の後に流す。
                #[cfg(debug_assertions)]
                if let Ok(script) = std::env::var("NECODER_REVIEW_PROBE") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(3200))
                                .await;
                            for command in script.split(';').map(str::trim) {
                                if let Some(milliseconds) = command.strip_prefix("wait:") {
                                    let milliseconds = milliseconds.parse::<u64>().unwrap_or(500);
                                    cx.background_executor()
                                        .timer(std::time::Duration::from_millis(milliseconds))
                                        .await;
                                    continue;
                                }
                                let command = command.to_string();
                                if let Err(error) = handle.update(cx, |workspace, window, cx| {
                                    workspace.debug_review_probe(&command, window, cx);
                                }) {
                                    eprintln!("review probe: {error:#}");
                                }
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(250))
                                    .await;
                            }
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_CHAT_PROBE="open;seed;wait:800;state" で Chat モードを駆動する
                // （`;` 区切りで順に実行。`wait:<ms>` はその場で待つ）。
                #[cfg(debug_assertions)]
                if let Ok(script) = std::env::var("NECODER_CHAT_PROBE") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(1800))
                                .await;
                            for command in script.split(';').map(str::trim) {
                                if let Some(milliseconds) = command.strip_prefix("wait:") {
                                    let milliseconds = milliseconds.parse::<u64>().unwrap_or(500);
                                    cx.background_executor()
                                        .timer(std::time::Duration::from_millis(milliseconds))
                                        .await;
                                    continue;
                                }
                                let command = command.to_string();
                                let _ = handle.update(cx, |workspace, window, cx| {
                                    workspace.debug_chat_probe(&command, window, cx);
                                });
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(250))
                                    .await;
                            }
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_GIT_PROBE="open;row:0;type:fix;commit;wait:800;details" でソース管理
                // パネルを駆動する（`;` 区切りで順に実行。`wait:<ms>` はその場で待つ）。
                #[cfg(debug_assertions)]
                if let Ok(script) = std::env::var("NECODER_GIT_PROBE") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(1800))
                                .await;
                            for command in script.split(';').map(str::trim) {
                                if let Some(milliseconds) = command.strip_prefix("wait:") {
                                    let milliseconds = milliseconds.parse::<u64>().unwrap_or(500);
                                    cx.background_executor()
                                        .timer(std::time::Duration::from_millis(milliseconds))
                                        .await;
                                    continue;
                                }
                                let command = command.to_string();
                                let _ = handle.update(cx, |workspace, window, cx| {
                                    workspace.debug_git_probe(&command, window, cx);
                                });
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(250))
                                    .await;
                            }
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_TERMINAL_PROBE="open;wait:1500;select:1,0-1,30;find:hit" で下ドックの
                // 端末を駆動する（`;` 区切りで順に実行。`wait:<ms>` はその場で待つ）。端末へ文字を
                // 出すのは NECODER_TERM_SCRIPT（起動時に sh で実行する文）と組み合わせる。
                #[cfg(debug_assertions)]
                if let Ok(script) = std::env::var("NECODER_TERMINAL_PROBE") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(600))
                                .await;
                            for command in script.split(';').map(str::trim) {
                                if let Some(milliseconds) = command.strip_prefix("wait:") {
                                    let milliseconds = milliseconds.parse::<u64>().unwrap_or(500);
                                    cx.background_executor()
                                        .timer(std::time::Duration::from_millis(milliseconds))
                                        .await;
                                    continue;
                                }
                                let command = command.to_string();
                                if let Err(error) = handle.update(cx, |workspace, window, cx| {
                                    workspace.debug_terminal_probe(&command, window, cx);
                                }) {
                                    eprintln!("TERMINAL_PROBE: 窓が無い: {error:#}");
                                }
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(250))
                                    .await;
                            }
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_WEB_PREVIEW_PROBE="open:http://127.0.0.1:8000/;wait:1500;state" で
                // Web タブを駆動する（`;` 区切り・改行を含む時は改行区切り＝`eval:` に `;` を書ける。
                // `wait:<ms>` はその場で待つ）。WKWebView の中身は offscreen 画像に写らないので、
                // ページ側は `eval:` の結果（標準エラー）で確かめる。
                #[cfg(debug_assertions)]
                if let Ok(script) = std::env::var("NECODER_WEB_PREVIEW_PROBE") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(1800))
                                .await;
                            let separator = if script.contains('\n') { '\n' } else { ';' };
                            for command in script.split(separator).map(str::trim) {
                                if command.is_empty() {
                                    continue;
                                }
                                if let Some(milliseconds) = command.strip_prefix("wait:") {
                                    let milliseconds = milliseconds.parse::<u64>().unwrap_or(500);
                                    cx.background_executor()
                                        .timer(std::time::Duration::from_millis(milliseconds))
                                        .await;
                                    continue;
                                }
                                // `click:<x>,<y>` = 窓の座標（論理 px）でクリックを流す（Markdown プレビューの
                                // リンクなど、実際の当たり判定まで通したい時）。Workspace を借りたまま流すと
                                // リスナーが Workspace を借り直して二重貸しになるので、窓だけを借りて流す。
                                if let Some(coordinates) = command.strip_prefix("click:") {
                                    let values: Vec<f32> = coordinates
                                        .split(',')
                                        .filter_map(|value| value.trim().parse().ok())
                                        .collect();
                                    if let [x, y] = values[..] {
                                        let position = point(px(x), px(y));
                                        let pressed =
                                            cx.update_window(handle.into(), |_, window, cx| {
                                                window.dispatch_event(
                                                    gpui::PlatformInput::MouseDown(
                                                        gpui::MouseDownEvent {
                                                            button: gpui::MouseButton::Left,
                                                            position,
                                                            modifiers: gpui::Modifiers::none(),
                                                            click_count: 1,
                                                            first_mouse: false,
                                                        },
                                                    ),
                                                    cx,
                                                );
                                            });
                                        // 押してから離すまでに 1 フレーム挟む（押した位置を覚えた要素が、次の
                                        // 描画で離す側の受け口を張る＝実際の手の操作と同じ順序）。
                                        cx.background_executor()
                                            .timer(std::time::Duration::from_millis(150))
                                            .await;
                                        let released =
                                            cx.update_window(handle.into(), |_, window, cx| {
                                                window.dispatch_event(
                                                    gpui::PlatformInput::MouseUp(
                                                        gpui::MouseUpEvent {
                                                            button: gpui::MouseButton::Left,
                                                            position,
                                                            modifiers: gpui::Modifiers::none(),
                                                            click_count: 1,
                                                        },
                                                    ),
                                                    cx,
                                                );
                                            });
                                        if pressed.is_err() || released.is_err() {
                                            break; // 窓が閉じた
                                        }
                                    }
                                    continue;
                                }
                                let command = command.to_string();
                                let delivered = handle.update(cx, |workspace, window, cx| {
                                    workspace.debug_web_preview_probe(&command, window, cx);
                                });
                                if delivered.is_err() {
                                    break; // 窓が閉じた
                                }
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(250))
                                    .await;
                            }
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_EXPLORER_PROBE="expand:src;menu:src/a.rs" でエクスプローラと検索を
                // 駆動する（`;` 区切りで順に実行。`wait:<ms>` はその場で待つ）。
                #[cfg(debug_assertions)]
                if let Ok(script) = std::env::var("NECODER_EXPLORER_PROBE") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(1800))
                                .await;
                            for command in script.split(';').map(str::trim) {
                                if let Some(milliseconds) = command.strip_prefix("wait:") {
                                    let milliseconds = milliseconds.parse::<u64>().unwrap_or(500);
                                    cx.background_executor()
                                        .timer(std::time::Duration::from_millis(milliseconds))
                                        .await;
                                    continue;
                                }
                                let command = command.to_string();
                                if let Err(error) = handle.update(cx, |workspace, window, cx| {
                                    workspace.debug_explorer_probe(&command, window, cx);
                                }) {
                                    eprintln!("EXPLORER_PROBE: 窓が無い: {error:#}");
                                    return;
                                }
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(250))
                                    .await;
                            }
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_AGENT_FULLSCREEN_PROBE=1 で AI 全画面（⌘⇧⏎）を駆動する。
                if std::env::var("NECODER_AGENT_FULLSCREEN_PROBE").is_ok_and(|value| value == "1") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(2600))
                                .await;
                            let _ = handle.update(cx, |workspace, window, cx| {
                                workspace.debug_agent_full_screen(window, cx);
                            });
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_HISTORY_PROBE="seed;open;query:rope" でスレッド履歴（⌘⇧H・O15）を
                // 駆動する（2s 後・`;` 区切りで順に実行。`wait:<ms>` はその場で待つ）。`1` = 開くだけ。
                #[cfg(debug_assertions)]
                if let Ok(script) = std::env::var("NECODER_HISTORY_PROBE") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(2000))
                                .await;
                            for command in script.split(';').map(str::trim) {
                                if command.is_empty() {
                                    continue;
                                }
                                if let Some(milliseconds) = command.strip_prefix("wait:") {
                                    let milliseconds = milliseconds.parse::<u64>().unwrap_or(500);
                                    cx.background_executor()
                                        .timer(std::time::Duration::from_millis(milliseconds))
                                        .await;
                                    continue;
                                }
                                let command = command.to_string();
                                if let Err(error) = handle.update(cx, |workspace, window, cx| {
                                    workspace.debug_history_probe(&command, window, cx);
                                }) {
                                    eprintln!("NECODER_HISTORY_PROBE: 窓が無い: {error:#}");
                                }
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(250))
                                    .await;
                            }
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_TERM_LINK_PROBE="path:line" でターミナルを開き、リンククリック相当の
                // イベントを直接発火（emit → ジャンプの結線検証・M13。座標→リンクの hit 判定は人の手番）。
                if let Ok(probe) = std::env::var("NECODER_TERM_LINK_PROBE") {
                    if let Some((path, line)) = probe.rsplit_once(':') {
                        if let (path, Ok(line)) = (path.to_string(), line.parse::<u32>()) {
                            if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                                cx.spawn(async move |_workspace, cx| {
                                    cx.background_executor()
                                        .timer(std::time::Duration::from_millis(2500))
                                        .await;
                                    let _ = handle.update(cx, |workspace, window, cx| {
                                        workspace.debug_terminal_link(path, line, window, cx);
                                    });
                                })
                                .detach();
                            }
                        }
                    }
                }
                // 開発用: NECODER_PALETTE_PROBE="<query>" で ⌘⇧P を開く（2s 後・M13 の描画検証）。
                // NECODER_PALETTE_CONFIRM=1 で先頭候補を確定（dispatch まで通す）。
                if let Ok(query) = std::env::var("NECODER_PALETTE_PROBE") {
                    let confirm = std::env::var("NECODER_PALETTE_CONFIRM").is_ok_and(|v| v == "1");
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(2000))
                                .await;
                            let _ = handle.update(cx, |workspace, window, cx| {
                                workspace.debug_palette_probe(query, confirm, window, cx);
                            });
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_SLASH_PROBE="/co" で Agent パネルの composer に入力して `/` 補完を
                // 開く（2s 後・O2 の描画検証）。NECODER_SLASH_PROBE_FAKE=1 で偽のコマンド一覧を使う
                // （無ければ先張りしたセッションが送ってくる本物の一覧・送信はしない）。
                #[cfg(debug_assertions)]
                if let Ok(text) = std::env::var("NECODER_SLASH_PROBE") {
                    let fake = std::env::var("NECODER_SLASH_PROBE_FAKE").is_ok_and(|v| v == "1");
                    let delay_ms = std::env::var("NECODER_SLASH_PROBE_DELAY_MS")
                        .ok()
                        .and_then(|value| value.parse::<u64>().ok())
                        .unwrap_or(2000);
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(delay_ms))
                                .await;
                            if let Err(error) = handle.update(cx, |workspace, window, cx| {
                                workspace.debug_slash_probe(&text, fake, window, cx);
                            }) {
                                eprintln!("NECODER_SLASH_PROBE: 窓が無い: {error:#}");
                            }
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_SHELL_PROBE=1|expanded で composer の `!`（シェルモード・#37）を
                // 本物の経路で走らせ、`!` の行・ヒント・添える予定のチップを写す（2s 後）。
                #[cfg(debug_assertions)]
                if let Ok(mode) = std::env::var("NECODER_SHELL_PROBE") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(2000))
                                .await;
                            if let Err(error) = handle.update(cx, |workspace, window, cx| {
                                workspace.debug_shell_probe(&mode, window, cx);
                            }) {
                                eprintln!("NECODER_SHELL_PROBE: 窓が無い: {error:#}");
                            }
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_USAGE_PROBE="limits;codex;seed;popover" で使用量（O11）の表示を組み立てる
                // （2s 後）。レート制限はスレッドの on_event を通し、Codex は app-server を起こさずに値を置く。
                // `seed` は NECODER_HOME で隔離している時だけ DB に書く。
                #[cfg(debug_assertions)]
                if let Ok(commands) = std::env::var("NECODER_USAGE_PROBE") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(2000))
                                .await;
                            if let Err(error) = handle.update(cx, |workspace, window, cx| {
                                workspace.debug_usage_probe(&commands, window, cx);
                            }) {
                                eprintln!("NECODER_USAGE_PROBE: 窓が無い: {error:#}");
                            }
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_FINDER_PROBE=1 で ⌘P ファイルファインダを開く（2s 後・
                // 空プロジェクトの作成アクション検証）。NECODER_FINDER_CONFIRM=1 で先頭候補の確定まで通す。
                if std::env::var("NECODER_FINDER_PROBE").is_ok_and(|v| v == "1") {
                    let confirm = std::env::var("NECODER_FINDER_CONFIRM").is_ok_and(|v| v == "1");
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(2000))
                                .await;
                            let _ = handle.update(cx, |workspace, window, cx| {
                                workspace.debug_file_finder_probe(confirm, window, cx);
                            });
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_DROP_PROBE="move:<src>:<dir>"|"copy:<絶対src>:<dir>" で
                // エクスプローラ D&D の落着処理を直接叩く（2s 後・配線検証）。
                if let Ok(spec) = std::env::var("NECODER_DROP_PROBE") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(2000))
                                .await;
                            let _ = handle.update(cx, |workspace, window, cx| {
                                workspace.debug_drop_probe(&spec, window, cx);
                            });
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_TODOS_PROBE=1 で Todo ボードを開く（2s 後・M12-10 の描画検証）。
                if std::env::var_os("NECODER_TODOS_PROBE").is_some() {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(2000))
                                .await;
                            let _ = handle.update(cx, |workspace, window, cx| {
                                workspace.debug_open_todo_board(window, cx);
                            });
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_DIFF_PROBE=1 でアクティブファイルの diff タブを開く（2s 後）。
                if std::env::var_os("NECODER_DIFF_PROBE").is_some() {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(2000))
                                .await;
                            let _ = handle.update(cx, |workspace, window, cx| {
                                workspace.debug_open_diff(window, cx);
                            });
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_OUTLINE_PROBE=1 で ⌘⇧O アウトラインを開く（2s 後・LSP 不要）。
                if std::env::var_os("NECODER_OUTLINE_PROBE").is_some() {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(2000))
                                .await;
                            let _ = handle.update(cx, |workspace, window, cx| {
                                workspace.debug_outline_probe(window, cx);
                            });
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_REFERENCES_PROBE="row:col" で ⇧F12 参照検索（既定 8s 後）。
                if let Ok(probe) = std::env::var("NECODER_REFERENCES_PROBE") {
                    if let Some((row, column)) = probe.split_once(':').and_then(|(r, c)| {
                        Some((r.parse::<usize>().ok()?, c.parse::<usize>().ok()?))
                    }) {
                        if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                            let delay_ms = std::env::var("NECODER_TYPE_PROBE_DELAY_MS")
                                .ok()
                                .and_then(|value| value.parse::<u64>().ok())
                                .unwrap_or(8000);
                            cx.spawn(async move |_workspace, cx| {
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(delay_ms))
                                    .await;
                                let _ = handle.update(cx, |workspace, window, cx| {
                                    workspace.debug_references_probe(row, column, window, cx);
                                });
                            })
                            .detach();
                        }
                    }
                }
                // 開発用: NECODER_CODEACTION_PROBE="row:col" で ⌘. を開く（既定 8s 後）。
                if let Ok(probe) = std::env::var("NECODER_CODEACTION_PROBE") {
                    if let Some((row, column)) = probe.split_once(':').and_then(|(r, c)| {
                        Some((r.parse::<usize>().ok()?, c.parse::<usize>().ok()?))
                    }) {
                        if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                            let delay_ms = std::env::var("NECODER_TYPE_PROBE_DELAY_MS")
                                .ok()
                                .and_then(|value| value.parse::<u64>().ok())
                                .unwrap_or(8000);
                            let confirm = std::env::var_os("NECODER_CODEACTION_CONFIRM").is_some();
                            cx.spawn(async move |_workspace, cx| {
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(delay_ms))
                                    .await;
                                let _ = handle.update(cx, |workspace, window, cx| {
                                    workspace.debug_code_actions_probe(row, column, window, cx);
                                });
                                if confirm {
                                    cx.background_executor()
                                        .timer(std::time::Duration::from_millis(2500))
                                        .await;
                                    let _ = handle.update(cx, |workspace, window, cx| {
                                        workspace.debug_confirm_code_action(window, cx);
                                    });
                                    // resolve → 適用 → 保存の余韻。
                                    cx.background_executor()
                                        .timer(std::time::Duration::from_millis(1500))
                                        .await;
                                    let _ = handle.update(cx, |workspace, window, cx| {
                                        workspace.debug_confirm_code_action(window, cx);
                                    });
                                }
                            })
                            .detach();
                        }
                    }
                }
                // 開発用: NECODER_MD_PREVIEW_PROBE=1 でアクティブ .md を整形プレビュー（rendered）にする。
                if std::env::var("NECODER_MD_PREVIEW_PROBE").is_ok_and(|value| value == "1") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(500))
                                .await;
                            let _ = handle.update(cx, |workspace, _window, cx| {
                                workspace.debug_markdown_preview(cx);
                            });
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_HTML_PREVIEW_PROBE=1 でアクティブ .html を OS 標準 WebView で表示する。
                if std::env::var("NECODER_HTML_PREVIEW_PROBE").is_ok_and(|value| value == "1") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(500))
                                .await;
                            let _ = handle.update(cx, |workspace, _window, cx| {
                                workspace.debug_html_preview(cx);
                            });
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_HTML_PREVIEW_TOGGLE_MS=3000,9000 で指定時刻（ms）ごとに
                // source ⇄ preview をトグルする（WebView 自動破棄→遅延再生成の offscreen 検証）。
                if let Ok(schedule) = std::env::var("NECODER_HTML_PREVIEW_TOGGLE_MS") {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        for delay_ms in schedule
                            .split(',')
                            .filter_map(|value| value.trim().parse::<u64>().ok())
                        {
                            cx.spawn(async move |_workspace, cx| {
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(delay_ms))
                                    .await;
                                let _ = handle.update(cx, |workspace, _window, cx| {
                                    workspace.debug_html_preview_toggle(cx);
                                });
                            })
                            .detach();
                        }
                    }
                }
                // 開発用: NECODER_FORMAT_PROBE=1 で LSP 初期化後にフォーマット→保存を実行（既定 8s 後）。
                if std::env::var_os("NECODER_FORMAT_PROBE").is_some() {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        let delay_ms = std::env::var("NECODER_TYPE_PROBE_DELAY_MS")
                            .ok()
                            .and_then(|value| value.parse::<u64>().ok())
                            .unwrap_or(8000);
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(delay_ms))
                                .await;
                            let _ = handle.update(cx, |workspace, window, cx| {
                                workspace.debug_format_probe(window, cx);
                            });
                        })
                        .detach();
                    }
                }
                // 開発用: NECODER_HOTEXIT_AUTORESTORE=1 で復元バーの「復元」を自動で押す（1.5s 後）。
                if std::env::var_os("NECODER_HOTEXIT_AUTORESTORE").is_some() {
                    if let Some(handle) = window.window_handle().downcast::<Workspace>() {
                        cx.spawn(async move |_workspace, cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(1500))
                                .await;
                            let _ = handle.update(cx, |workspace, window, cx| {
                                workspace.debug_restore_hot_exit(window, cx);
                            });
                        })
                        .detach();
                    }
                }
                if let Some(paths) = extra_tabs {
                    workspace.open_paths(paths, window, cx);
                }
                // 開発用: NECODER_BUFFER_SEARCH=<query> で ⌘F バーを開いた状態で撮る
                // （NECODER_BUFFER_REPLACE=<text> があれば置換行も開く）。
                if let Ok(query) = std::env::var("NECODER_BUFFER_SEARCH") {
                    let replace = std::env::var("NECODER_BUFFER_REPLACE").ok();
                    workspace.debug_open_buffer_search(query, replace, window, cx);
                } else {
                    let handle = workspace.focus_handle(cx);
                    window.focus(&handle, cx);
                }
            }) {
                eprintln!("初期化に失敗: {error}");
            }
            // 開発用: NECODER_TYPE_PROBE="row:col:text"（0 始まり）で起動後にタイプを注入する
            // （補完の自動トリガ検証。LSP の初期化を待つため NECODER_TYPE_PROBE_DELAY_MS 後・既定 5000）。
            if let Ok(probe) = std::env::var("NECODER_TYPE_PROBE") {
                let parts: Vec<&str> = probe.splitn(3, ':').collect();
                if let [row, column, text] = parts[..] {
                    if let (Ok(row), Ok(column)) = (row.parse::<usize>(), column.parse::<usize>()) {
                        let text = text.to_string();
                        let delay_ms = std::env::var("NECODER_TYPE_PROBE_DELAY_MS")
                            .ok()
                            .and_then(|value| value.parse::<u64>().ok())
                            .unwrap_or(5000);
                        let probe_window = window;
                        cx.spawn(async move |cx| {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(delay_ms))
                                .await;
                            let result = probe_window.update(cx, |workspace, window, cx| {
                                workspace.debug_type_probe(row, column, text, window, cx);
                            });
                            if let Err(error) = result {
                                eprintln!("type probe 失敗: {error:?}");
                            }
                        })
                        .detach();
                    }
                }
            }
            // 開発用: NECODER_HOVER_PROBE="row:col"（0 始まり）でキャレットを置き ⌘K ⌘I 相当の hover を出す。
            if let Ok(probe) = std::env::var("NECODER_HOVER_PROBE") {
                if let Some((row, column)) = probe.split_once(':').and_then(|(row, column)| {
                    Some((row.parse::<usize>().ok()?, column.parse::<usize>().ok()?))
                }) {
                    let delay_ms = std::env::var("NECODER_TYPE_PROBE_DELAY_MS")
                        .ok()
                        .and_then(|value| value.parse::<u64>().ok())
                        .unwrap_or(5000);
                    let probe_window = window;
                    cx.spawn(async move |cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(delay_ms))
                            .await;
                        let result = probe_window.update(cx, |workspace, window, cx| {
                            workspace.debug_hover_probe(row, column, window, cx);
                        });
                        if let Err(error) = result {
                            eprintln!("hover probe 失敗: {error:?}");
                        }
                    })
                    .detach();
                }
            }
            // 開発用: NECODER_RAIL_PROBE=open-branch:<name>|remove-active でレールのフローを実駆動（M10-2 検証）。
            if let Ok(probe) = std::env::var("NECODER_RAIL_PROBE") {
                let delay_ms = std::env::var("NECODER_RAIL_PROBE_DELAY_MS")
                    .ok()
                    .and_then(|value| value.parse::<u64>().ok())
                    .unwrap_or(400);
                let probe_window = window;
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(delay_ms))
                        .await;
                    let result = probe_window.update(cx, |workspace, window, cx| {
                        workspace.debug_rail_probe(&probe, window, cx);
                    });
                    if let Err(error) = result {
                        eprintln!("rail probe 失敗: {error:?}");
                    }
                })
                .detach();
            }
        }
        // 書類 open は Dock の reopen と別イベント。最後の窓を閉じていても窓を復帰し、
        // 起動時に捕まえた窓ではなく現在の最前面の Workspace へ届ける。
        let mut open_urls_rx = open_urls_rx;
        cx.spawn(async move |cx| {
            use futures::StreamExt as _;
            while let Some(urls) = open_urls_rx.next().await {
                let paths = external_url_paths(&urls);
                if paths.is_empty() {
                    continue;
                }
                cx.update(|cx| {
                    reopen_windows(cx);
                    let target = cx
                        .window_stack()
                        .unwrap_or_else(|| cx.windows())
                        .into_iter()
                        .find_map(|window| window.downcast::<Workspace>());
                    if let Some(target) = target {
                        if let Err(error) = target.update(cx, |workspace, window, cx| {
                            workspace.open_external_paths(paths, window, cx);
                            window.activate_window();
                        }) {
                            eprintln!("外部からのフォルダーを開けません: {error:#}");
                        }
                    }
                });
            }
        })
        .detach();
        if std::env::var_os("NECODER_STARTUP_LOG").is_some() {
            println!("startup_ms={:.1}", startup.elapsed().as_secs_f64() * 1000.0);
        }
        cx.activate(true);
        maybe_capture_screenshot(window, cx);
    });
}

/// 開発用ヘッドレススクショ: `NECODER_SCREENSHOT=<path>` で数フレーム後に render_to_image →
/// PNG 保存 → 終了。`--features screenshot` 時のみ（test-support で render_to_image を使うため）。
/// このオフスクリーン経路は font-kit 経由でグリフ（テキスト）も写る。
/// 連写: `NECODER_SCREENSHOT_FRAMES=<n>` + `NECODER_SCREENSHOT_INTERVAL_MS=<ms>`（既定 500）で
/// 1回の起動から n 枚を等間隔保存（`shot.png` → `shot-000.png`, `shot-001.png`, …）。
/// ACP ストリーミングやマスコットのアニメを GIF 化する素材撮りに使う。
#[cfg(feature = "screenshot")]
fn maybe_capture_screenshot(window: gpui::WindowHandle<Workspace>, cx: &mut App) {
    use std::time::Duration;
    let Ok(screenshot_path) = std::env::var("NECODER_SCREENSHOT") else {
        return;
    };
    cx.spawn(async move |cx| {
        // 既定 600ms。ACP プローブ検証時は NECODER_SCREENSHOT_DELAY_MS で応答到着まで延ばす。
        let delay_ms = std::env::var("NECODER_SCREENSHOT_DELAY_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(600);
        let frames = std::env::var("NECODER_SCREENSHOT_FRAMES")
            .ok()
            .and_then(|value| value.parse::<u32>().ok())
            .filter(|count| *count >= 1)
            .unwrap_or(1);
        let interval_ms = std::env::var("NECODER_SCREENSHOT_INTERVAL_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(500);
        cx.background_executor()
            .timer(Duration::from_millis(delay_ms))
            .await;
        let capture_started = std::time::Instant::now();
        for frame in 0..frames {
            if frame > 0 {
                cx.background_executor()
                    .timer(Duration::from_millis(interval_ms))
                    .await;
            }
            // 連写時は `shot.png` → `shot-007.png` の形で連番を差し込む。
            let frame_path = if frames == 1 {
                screenshot_path.clone()
            } else {
                let path = std::path::Path::new(&screenshot_path);
                let stem = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or("shot");
                let parent = path.parent().unwrap_or_else(|| std::path::Path::new("."));
                parent
                    .join(format!("{stem}-{frame:03}.png"))
                    .to_string_lossy()
                    .into_owned()
            };
            let captured =
                cx.update(|cx| window.update(cx, |_root, window, _cx| window.render_to_image()));
            match captured {
                Ok(Ok(image)) => match image.save(&frame_path) {
                    // 経過 ms は連写を動画へ組み直すとき（実時間タイムスタンプ）に使う。
                    Ok(()) => eprintln!(
                        "スクショ保存: {frame_path} @{}ms",
                        capture_started.elapsed().as_millis()
                    ),
                    Err(error) => eprintln!("PNG 保存失敗: {error}"),
                },
                Ok(Err(error)) => eprintln!("render_to_image 失敗: {error:?}"),
                Err(error) => eprintln!("ウィンドウ更新失敗: {error:?}"),
            }
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

#[cfg(not(feature = "screenshot"))]
fn maybe_capture_screenshot(_window: gpui::WindowHandle<Workspace>, _cx: &mut App) {}

#[cfg(test)]
mod tests {
    use super::Assets;
    use gpui::AssetSource;

    /// 引数なしの起動: Finder（`/`）・ホーム・実行ファイルの置き場はプロジェクトとして開かない。
    #[test]
    fn launch_folders_that_are_not_projects_are_skipped() {
        let root = std::env::temp_dir().join(format!("necoder-launch-{}", std::process::id()));
        let home = root.join("home");
        let install = root.join("install");
        let project = home.join("project");
        std::fs::create_dir_all(&project).expect("作れる");
        std::fs::create_dir_all(&install).expect("作れる");
        let top = std::path::Path::new(std::path::MAIN_SEPARATOR_STR);
        assert!(!super::opens_as_project(top, Some(&home), Some(&install)));
        assert!(!super::opens_as_project(&home, Some(&home), Some(&install)));
        assert!(!super::opens_as_project(
            &install,
            Some(&home),
            Some(&install)
        ));
        assert!(super::opens_as_project(
            &project,
            Some(&home),
            Some(&install)
        ));
        assert!(super::opens_as_project(&project, None, None));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn external_file_urls_preserve_folder_names() {
        let folder = std::env::temp_dir().join("folder with spaces 日本語 #1");
        let urls = vec![
            url::Url::from_directory_path(&folder)
                .expect("絶対パス")
                .into(),
            "https://example.com/ignored".into(),
            "invalid url".into(),
        ];
        assert_eq!(super::external_url_paths(&urls), vec![folder]);
    }

    /// `assets/icons/` に置いた SVG は全て `Assets` の埋め込み表に登録されていること。
    /// 登録漏れは `svg().path(...)` が黙って何も描かない（2026-09-03 の診断アイコン欠落）ので、ここで落とす。
    #[test]
    fn every_icon_file_is_registered() {
        let icons_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons");
        let mut unregistered = Vec::new();
        for entry in std::fs::read_dir(&icons_dir).expect("assets/icons を読めること") {
            let entry = entry.expect("ディレクトリエントリを読めること");
            let file_name = entry.file_name().to_string_lossy().into_owned();
            if !file_name.ends_with(".svg") {
                continue;
            }
            let asset_path = format!("icons/{file_name}");
            match Assets.load(&asset_path) {
                Ok(Some(bytes)) if !bytes.is_empty() => {}
                _ => unregistered.push(asset_path),
            }
        }
        assert!(
            unregistered.is_empty(),
            "main.rs の Assets 表に未登録のアイコン: {unregistered:?}"
        );
    }
}
