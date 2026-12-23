//! settings — settings_core（純ロジック・GPUI 非依存）を GPUI アプリに載せる**反応的レイヤ**。
//!
//! 設計（ユーザー確定 2026-07-12）: **settings.json を唯一の真実**にし、UI トグル / CLI / MCP / 手編集は
//! すべてこの 1 つの store の「書き手」にする。3つを別々に作るとズレるので 1 本に集約する。
//! - 真実: [`settings_core::SettingsStore`]（default→user→project の3層マージ）
//! - 反応: [`SettingsGlobal`]（gpui `Global`）。ビューは `cx.observe_global::<SettingsGlobal>` で変化に反応
//! - 監視: user/project の `settings.json` の mtime を ~1.2s poll し、**実際に解決値が変わった時だけ**
//!   `update_global`＝無変化では observer を起こさない（**idle 0% を保つ**）。手編集・別プロセス CLI もこれで反映
//! - in-proc（UI トグル・in-proc MCP）は [`set_user_value`] で即時反映 + 永続化（poll を待たない）
//!
//! 監視は poll（mtime 差分）。真の event-driven（FSEvents/notify）へは後で差し替え可能だが、
//! 2 回の stat / 1.2s は事実上 0% で再描画も起こさない（変化時のみ）。

use editor_view::EditorView;
use gpui::{
    div, prelude::*, px, svg, App, BorrowAppContext, Context, Div, Entity, EventEmitter,
    FontWeight, Global, Hsla, IntoElement, MouseButton, Render, SharedString, Stateful, Window,
};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use theme_core::Theme;
mod add_agent;
mod agent_launch;
mod agent_setup;
mod agents_page;
mod connections;
mod connectors_page;
mod remote;
mod theme_colors;

pub use agent_launch::set_agent_server;
pub use agents_page::AgentHost;
use agents_page::{releases_captain, RemoteFacts};
pub use connections::{connection_harnesses, connection_name, refusal_text};

pub use settings_core::{
    persist_agent_config_default, persist_mcp_enabled, persist_user_value, persist_user_values,
    user_settings_path, ConnectionProtocol, ConnectionSetting, Density, McpServerSetting,
    QuickCommandSetting, Settings, SettingsStore, UnreadableSettings,
};

/// 接続の API キーの置き場（issue #38 H3）。**アプリの起動（main）だけが OS のキーチェーンを置く** —
/// 置かれていなければメモリだけの置き場（テスト・隔離した offscreen の起動が本物のキーチェーンに
/// 触れない）。
pub struct SecretStoreGlobal(pub std::sync::Arc<dyn acp_client::connections::secrets::SecretStore>);

impl Global for SecretStoreGlobal {}

impl Default for SecretStoreGlobal {
    fn default() -> Self {
        Self(std::sync::Arc::new(
            acp_client::connections::secrets::MemoryStore::default(),
        ))
    }
}

/// キーの置き場を決める（main が起動時に 1 回・OS のキーチェーン）。
pub fn install_secret_store(
    store: std::sync::Arc<dyn acp_client::connections::secrets::SecretStore>,
    cx: &mut App,
) {
    cx.set_global(SecretStoreGlobal(store));
}

/// アプリの起動（main）が呼ぶ: 接続のキーの置き場を OS のキーチェーンにする。
///
/// 開発用（debug ビルドだけ）: `NECODER_SECRET_STORE=memory` ならメモリだけの置き場にする（隔離した
/// offscreen の撮影が本物のキーチェーンに触れない）。`memory:<id>,<id>` で、その接続に撮影用の偽のキーを
/// 置いておく（「キーチェーンにあります」の見た目を撮る）。
pub fn install_os_keychain(cx: &mut App) {
    use acp_client::connections::secrets::SecretStore as _;
    #[cfg(debug_assertions)]
    if let Some(seed) = std::env::var("NECODER_SECRET_STORE")
        .ok()
        .and_then(|value| value.strip_prefix("memory").map(str::to_string))
    {
        let store = acp_client::connections::secrets::MemoryStore::default();
        for id in seed
            .trim_start_matches(':')
            .split(',')
            .filter(|id| !id.is_empty())
        {
            if let Err(error) = store.set(id, "necoder-offscreen-dummy-key") {
                eprintln!("撮影用のキーを置けない: {error:#}");
            }
        }
        install_secret_store(std::sync::Arc::new(store), cx);
        return;
    }
    install_secret_store(
        std::sync::Arc::new(acp_client::connections::secrets::Keychain),
        cx,
    );
}

/// キーの置き場（置かれていなければメモリだけの置き場をここで置く）。読み書きはキーチェーンの許可の
/// ダイアログで止まりうるので、背景のスレッドで使うこと。
pub fn secret_store(
    cx: &mut App,
) -> std::sync::Arc<dyn acp_client::connections::secrets::SecretStore> {
    cx.default_global::<SecretStoreGlobal>().0.clone()
}

/// 設定の接続（`connections.<id>`）を acp_client の言葉へ写す（名前は `name` → ひな形の名前 → id）。
pub fn connection_of(id: &str, setting: &ConnectionSetting) -> acp_client::connections::Connection {
    acp_client::connections::Connection {
        id: id.to_string(),
        name: connection_name(id, setting),
        preset: setting.preset.clone(),
        protocol: match setting.protocol {
            ConnectionProtocol::Anthropic => acp_client::connections::Protocol::Anthropic,
            ConnectionProtocol::OpenAi => acp_client::connections::Protocol::OpenAi,
        },
        base_url: setting.base_url.clone(),
    }
}

/// エージェント（`AgentKind::id`）が次のセッションで使う接続（`agent_connections`・issue #38 H3）。
/// 決めていない・指している接続が無ければ `None`（自分のログインのまま）。
pub fn agent_connection(
    settings: &Settings,
    agent_id: &str,
) -> Option<acp_client::connections::Connection> {
    settings
        .connection_for(agent_id)
        .map(|(id, setting)| connection_of(id, setting))
}

/// [`agent_connection`] の今の設定版（設定全体を写さずに引く・描画からも呼ぶ）。
pub fn agent_connection_in(
    cx: &App,
    agent_id: &str,
) -> Option<acp_client::connections::Connection> {
    cx.try_global::<SettingsGlobal>()
        .and_then(|global| agent_connection(global.settings(), agent_id))
}

/// `connections.<id>` を書く（`None` = 消す・指していた `agent_connections` も消える）。**即適用 + 永続化**。
/// キーは書かない（キーチェーンは呼び手が [`secret_store`] で）。
pub fn set_connection(
    cx: &mut App,
    connection_id: &str,
    setting: Option<&ConnectionSetting>,
) -> anyhow::Result<()> {
    write_user_file(cx, |path| {
        settings_core::persist_connection(path, connection_id, setting)
    })
}

/// `agent_connections.<agent_id>` を書く（`None` = 自分のログインに戻す）。**即適用 + 永続化**。
pub fn set_agent_connection(
    cx: &mut App,
    agent_id: &str,
    connection_id: Option<&str>,
) -> anyhow::Result<()> {
    write_user_file(cx, |path| {
        settings_core::persist_agent_connection(path, agent_id, connection_id)
    })
}

/// poll 間隔。手編集・CLI の反映がこの遅延内に起きる（in-proc は即時なので影響しない）。
const POLL_INTERVAL: Duration = Duration::from_millis(1200);

/// アプリ全体で共有する設定の真実（single source of truth）。
/// UI トグル・CLI・MCP・手編集がすべてここを更新し、`observe_global` で全ビューへ波及する。
pub struct SettingsGlobal {
    store: SettingsStore,
    /// 選べるエージェントの一覧（組み込み + `agent_servers` で足した物・H1）。store を差し替えるたびに
    /// 作り直す＝描画のたびに設定を写し直さない。
    catalog: acp_client::AgentCatalog,
    user_path: Option<PathBuf>,
    project_dir: Option<PathBuf>,
}

impl Global for SettingsGlobal {}

impl SettingsGlobal {
    /// 現在の解決済み設定。
    pub fn settings(&self) -> &Settings {
        self.store.settings()
    }

    /// ファイル群から読み直して store を差し替える。
    fn reload(&mut self) {
        self.replace_store(SettingsStore::load(
            self.user_path.as_deref(),
            self.project_dir.as_deref(),
        ));
    }

    /// store を差し替え、エージェントの一覧も同じ設定から作り直す（2 つがずれない唯一の入口）。
    fn replace_store(&mut self, store: SettingsStore) {
        self.catalog = agent_catalog_for(store.settings());
        self.store = store;
    }
}

/// 設定を読み込み、グローバルに載せ、ファイル監視（poll）を開始する。main が起動時に 1 回呼ぶ。
/// `project_dir` があれば `.necoder/settings.json` も監視・マージ対象になる。
pub fn init(user_path: Option<PathBuf>, project_dir: Option<PathBuf>, cx: &mut App) {
    let store = SettingsStore::load(user_path.as_deref(), project_dir.as_deref());
    cx.set_global(SettingsGlobal {
        catalog: agent_catalog_for(store.settings()),
        store,
        user_path: user_path.clone(),
        project_dir: project_dir.clone(),
    });
    // GPUI のアニメーション要素と自前 ticker が同じアクセシビリティ設定を見る。
    // global の live reload にも追従するため、設定画面／CLI／手編集のどれでも即座に静止・再開する。
    let apply_reduce_motion = |cx: &mut App| {
        cx.set_reduce_motion(get(cx).reduce_motion);
    };
    apply_reduce_motion(cx);
    cx.observe_global::<SettingsGlobal>(apply_reduce_motion)
        .detach();
    spawn_watcher(user_path, project_dir, cx);
}

/// 表示言語の「OS に合わせる」（O27）。設定画面ではこの値を選ぶと `locale` を消す（`null` = OS 追従）。
const LOCALE_FOLLOW_OS: &str = "auto";

/// 表示言語（`locale`）の変更をその場で効かせる（O27）。起動時の言語を当てた後に 1 回呼ぶ。
/// `None` に戻したら OS の言語を読み直す。描画のたびに `t!` で引く文字は窓を描き直せば変わる。
/// 起動時に作る macOS のメニューバーは次の起動から。
pub fn follow_locale(cx: &mut App) {
    follow_locale_with(cx, |locale| match locale {
        Some(code) => i18n::set_locale(code),
        None => i18n::init_from_os_locale(),
    });
}

/// [`follow_locale`] の本体。言語が変わった時だけ `apply` を呼んで窓を描き直す。
/// テストは `apply` を差し替える（i18n の言語はプロセス全体で 1 つなので、並んで走る
/// 他のテストの翻訳を途中で変えないため）。
fn follow_locale_with(cx: &mut App, apply: impl Fn(Option<&str>) + 'static) {
    let mut applied = get(cx).locale;
    cx.observe_global::<SettingsGlobal>(move |cx| {
        let locale = get(cx).locale;
        if locale == applied {
            return;
        }
        apply(locale.as_deref());
        applied = locale;
        cx.refresh_windows();
    })
    .detach();
}

/// ユーザーの keymap.json（user の settings.json と同じフォルダ）。キー割り当ての画面（O27）が読み書き
/// する。設定を初期化していなければ `None`（テストは一時フォルダの settings.json の隣になる）。
pub fn user_keymap_path(cx: &App) -> Option<PathBuf> {
    let global = cx.try_global::<SettingsGlobal>()?;
    Some(global.user_path.as_ref()?.parent()?.join("keymap.json"))
}

/// 設定の `agent_servers` のうち組み込みでない id を、足したエージェントとして acp_client の言葉へ写す
/// （H1）。acp_client は設定のスキーマを知らないので、写すのはこの層。組み込みの id はここでは
/// 落とさない（[`acp_client::AgentCatalog::new`] が「上書き」として扱う）。
pub fn custom_agent_specs(settings: &Settings) -> Vec<acp_client::CustomAgentSpec> {
    settings
        .agent_servers
        .iter()
        .filter(|(id, _)| {
            !acp_client::AGENTS
                .iter()
                .any(|agent| agent.id == id.as_str())
        })
        .map(|(id, setting)| {
            let launch = match setting {
                settings_core::AgentServerSetting::Custom {
                    command, args, env, ..
                } => acp_client::CustomLaunch::Command {
                    command: command.clone(),
                    args: args.clone(),
                    env: env.clone(),
                },
                // レジストリから足した物（H2）: id がレジストリの id。起動はレジストリの配布から。
                settings_core::AgentServerSetting::Registry { env, .. } => {
                    acp_client::CustomLaunch::Registry { env: env.clone() }
                }
            };
            acp_client::CustomAgentSpec {
                id: id.clone(),
                name: setting.name().map(str::to_string),
                launch,
            }
        })
        .collect()
}

/// 設定から選べるエージェントの一覧を作る。名前の無いレジストリの項目がある時だけレジストリの
/// キャッシュを読む（名前を引くため・ネットワークへは行かない）。
fn agent_catalog_for(settings: &Settings) -> acp_client::AgentCatalog {
    let specs = custom_agent_specs(settings);
    let needs_registry = specs.iter().any(|spec| {
        spec.name.is_none() && matches!(spec.launch, acp_client::CustomLaunch::Registry { .. })
    });
    let registry = if needs_registry {
        acp_client::registry::load_cached()
    } else {
        None
    };
    acp_client::AgentCatalog::new(specs, registry.as_ref())
}

/// 選べるエージェントの一覧（組み込み + 足した物）。設定を初期化していなければ組み込みだけ。
pub fn agent_catalog(cx: &App) -> acp_client::AgentCatalog {
    cx.try_global::<SettingsGlobal>()
        .map(|global| global.catalog.clone())
        .unwrap_or_default()
}

/// 表示名（スレッドの `agent`）からエージェントを引く（組み込み → 足した物）。
pub fn agent_by_label(cx: &App, label: &str) -> Option<acp_client::Agent> {
    agent_catalog(cx).by_label(label)
}

/// 表示名のエージェントを使うか（`enabled_agents`・O16）。一覧に無い名前は使う扱い（外す根拠が無い）。
pub fn agent_label_enabled(cx: &App, label: &str) -> bool {
    label_enabled_in(&get(cx), &agent_catalog(cx), label)
}

/// [`agent_label_enabled`] の本体（設定と一覧を渡せる）。
fn label_enabled_in(settings: &Settings, catalog: &acp_client::AgentCatalog, label: &str) -> bool {
    catalog
        .by_label(label)
        .is_none_or(|agent| settings.agent_enabled(agent.id()))
}

/// 既定のエージェント（新しいスレッド・Captain の提案・タイトル付けなどの道具役が使う）。
/// `None` = 使うエージェントが 1 つも無い（AI 機能を全部オフにしている）。
///
/// 決め方は [`resolve_default_agent`]。**どれかを必須にはしない** — 未導入の Claude Code が既定として
/// 外せず残る、という作りを 2026-10-09 にやめた（Codex だけ使いたい人が「Claude 必須」と読んだ）。
pub fn default_agent(cx: &App) -> Option<acp_client::Agent> {
    resolve_default_agent(
        &get(cx),
        &agent_catalog(cx),
        &acp_client::authenticated_agent_labels(),
    )
}

/// 既定のエージェントを決める本体（設定・一覧・ログインを確かめられた組み込みの表示名を渡せる）。
///
/// 1. `default_agent`（設定画面の「既定にする」で書かれた値）が**使う**エージェントならそれ。
///    人が決めた既定はドリフトしない（DECISIONS §8）。
/// 2. 空・一覧に無い・使わないにしたなら**自動**: ログインを確かめられた組み込み → 足したエージェント →
///    使うエージェントの先頭、の順で一覧の並びの最初。人が何も決めていないので、入れた物が選ばれる。
pub fn resolve_default_agent(
    settings: &Settings,
    catalog: &acp_client::AgentCatalog,
    signed_in: &[&str],
) -> Option<acp_client::Agent> {
    let enabled = |agent: &acp_client::Agent| settings.agent_enabled(agent.id());
    if let Some(chosen) = catalog.by_label(&settings.default_agent) {
        if enabled(&chosen) {
            return Some(chosen);
        }
    }
    let agents: Vec<acp_client::Agent> = catalog.agents().into_iter().filter(enabled).collect();
    agents
        .iter()
        .find(|agent| agent.builtin().is_some() && signed_in.contains(&agent.label()))
        .or_else(|| agents.iter().find(|agent| agent.custom().is_some()))
        .or_else(|| agents.first())
        .cloned()
}

/// 既定が人の決めた物ではなく自動で選ばれているか（設定画面の「★ 既定（自動）」）。
pub fn default_agent_is_automatic(settings: &Settings, catalog: &acp_client::AgentCatalog) -> bool {
    catalog
        .by_label(&settings.default_agent)
        .is_none_or(|chosen| !settings.agent_enabled(chosen.id()))
}

/// composer のピル・＋ Task の並べて比べるに出すエージェント（表示名）:ログインを確かめられた組み込み
/// と、設定で足した物（ログインは確かめようがないので全部）。使わないもの（O16）は除く。
pub fn selectable_agent_labels(cx: &App) -> Vec<SharedString> {
    let settings = get(cx);
    let catalog = agent_catalog(cx);
    acp_client::authenticated_agent_labels()
        .into_iter()
        .map(str::to_string)
        .chain(catalog.customs().iter().map(|custom| custom.label.clone()))
        .filter(|label| label_enabled_in(&settings, &catalog, label))
        .map(SharedString::from)
        .collect()
}

/// `agent_id` を使う / 使わないを入れ替えた後の `enabled_agents`（並びは保つ）。
pub fn toggled_enabled_agents(enabled: &[String], agent_id: &str) -> Vec<String> {
    if enabled.iter().any(|id| id == agent_id) {
        enabled
            .iter()
            .filter(|id| *id != agent_id)
            .cloned()
            .collect()
    } else {
        let mut next = enabled.to_vec();
        next.push(agent_id.to_string());
        next
    }
}

/// 現在の解決済み設定をクローンで取る。ビューは `cx.observe_global::<SettingsGlobal>` で変化に反応する。
/// グローバル未設定（init 前）でも安全に既定を返す。
pub fn get(cx: &App) -> Settings {
    cx.try_global::<SettingsGlobal>()
        .map(|global| global.settings().clone())
        .unwrap_or_default()
}

/// user 設定ファイルへ 1 点書いて、store を読み直す（observer が発火し全ビューへ波及する）。
/// 書けなかった時も読み直す＝画面はファイルの実際の値へ戻る。失敗は呼び手へ返し、
/// 呼び手が [`save_failure_message`] でトーストに出す（settings.json を黙って壊さない・黙って捨てない）。
fn write_user_file(
    cx: &mut App,
    write: impl FnOnce(&Path) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let path = cx
        .try_global::<SettingsGlobal>()
        .and_then(|global| global.user_path.clone());
    let result = match path {
        Some(path) => write(&path),
        None => Ok(()),
    };
    if cx.has_global::<SettingsGlobal>() {
        cx.update_global::<SettingsGlobal, _>(|global, _| global.reload());
    }
    if let Err(error) = &result {
        eprintln!("設定の保存に失敗: {error:#}");
    }
    result
}

/// user 設定の 1 キーを更新して**即適用 + 永続化**する（UI トグル・in-proc MCP から）。
/// 書き込み→再読込で observer が発火し、全ビューへ波及する。poll は待たない。
/// 既存の settings.json を読めない時は書かずに `Err`（[`UnreadableSettings`]）。
pub fn set_user_value(cx: &mut App, key: &str, value: serde_json::Value) -> anyhow::Result<()> {
    write_user_file(cx, |path| persist_user_value(path, key, value))
}

/// 複数のキーを 1 回の書き込み・1 回の再読込で更新する（一緒に変わる物・取り込み等）。
/// 途中まで書けた状態を残さない（読めなければどれも書かずに `Err`）。
pub fn set_user_values(cx: &mut App, values: Vec<(&str, serde_json::Value)>) -> anyhow::Result<()> {
    write_user_file(cx, |path| persist_user_values(path, values))
}

/// `agent_config_defaults.<agent_id>.<config_id>` の 1 点を更新して**即適用 + 永続化**する（composer ピルの sticky）。
/// `set_user_value` と同じ経路（書き込み→reload→observer 発火）。agent ごとに保つので選択が別 agent へ漏れない。
///
/// `config_id` / `value_id` は **ACP が広告した綴りそのまま**を渡すこと（表示名を渡してはいけない）。
/// necoder 側で綴りを作り直すと、次に広告と突き合わせたとき一致せずエージェント既定へ落ちる。
pub fn set_agent_config_default(
    cx: &mut App,
    agent_id: &str,
    config_id: &str,
    value_id: &str,
) -> anyhow::Result<()> {
    write_user_file(cx, |path| {
        persist_agent_config_default(path, agent_id, config_id, value_id)
    })
}

/// ピルの記憶（`agent_config_defaults.<agent_id>.<config_id>`）を 1 つ忘れる（**即適用 + 永続化**・O16）。
/// 次の新しいスレッドは、権限の既定（`agent_permission_default`）かエージェントの既定から始まる。
pub fn forget_agent_config_default(
    cx: &mut App,
    agent_id: &str,
    config_id: &str,
) -> anyhow::Result<()> {
    write_user_file(cx, |path| {
        settings_core::forget_agent_config_default(path, agent_id, config_id)
    })
}

/// 権限モードの既定（`"default"` / `"bypass"`）を選ぶ。全エージェントのピルの記憶（mode）も消して
/// 一括で揃える（**即適用 + 永続化**・O16）。
pub fn set_permission_default(cx: &mut App, value: &str) -> anyhow::Result<()> {
    write_user_file(cx, |path| {
        settings_core::persist_permission_default(path, value)
    })
}

/// 権限の既定が「聞かずに進める」（Yolo・O16）か。ストリームのイベントごとに読むので、設定全体を
/// 写さずに見る。
pub fn bypass_permissions_by_default(cx: &App) -> bool {
    cx.try_global::<SettingsGlobal>()
        .is_some_and(|global| global.settings().agent_permission_default == "bypass")
}

/// `agent_servers.<agent_id>.env.<var>` を更新して**即適用 + 永続化**する（`None` = 消す・O14）。
pub fn set_agent_server_env(
    cx: &mut App,
    agent_id: &str,
    var: &str,
    value: Option<&str>,
) -> anyhow::Result<()> {
    write_user_file(cx, |path| {
        settings_core::persist_agent_server_env(path, agent_id, var, value)
    })
}

/// アカウントのフォルダを指してログインを流すコマンド（POSIX シェル向け・パスは単引用符で囲む）。
pub(crate) fn account_login_command(var: &str, directory: &Path, login: &str) -> String {
    let quoted = directory.to_string_lossy().replace('\'', "'\\''");
    format!("{var}='{quoted}' {login}")
}

/// `<section>.<key>`（`chat.directory` など 1 段の入れ子）を更新して**即適用 + 永続化**する。
/// `set_user_value` と同じ経路（書き込み→reload→observer 発火）。
pub fn set_nested_user_value(
    cx: &mut App,
    section: &str,
    key: &str,
    value: serde_json::Value,
) -> anyhow::Result<()> {
    write_user_file(cx, |path| {
        settings_core::persist_nested_value(path, section, key, value)
    })
}

/// コネクタの道具 1 つの権限を更新して**即適用 + 永続化**する（確認カードの「常に許可」）。
pub fn set_connector_tool_level(
    cx: &mut App,
    key: &str,
    tool: String,
    level: settings_core::ConnectorToolLevel,
) -> anyhow::Result<()> {
    write_user_file(cx, |path| {
        settings_core::persist_connector_tools(path, key, &[tool], level)
    })
}

/// `theme_overrides.<theme>.<key>` を更新して**即適用 + 永続化**する（`None` = その色をテーマのデフォルトへ戻す）。
pub fn set_theme_override(
    cx: &mut App,
    theme: &str,
    key: &str,
    value: Option<&str>,
) -> anyhow::Result<()> {
    write_user_file(cx, |path| {
        settings_core::persist_theme_override(path, theme, key, value)
    })
}

/// `theme_overrides.<theme>` を丸ごと消して、そのテーマの色をすべてテーマのデフォルトへ戻す。
pub fn forget_theme_overrides(cx: &mut App, theme: &str) -> anyhow::Result<()> {
    write_user_file(cx, |path| {
        settings_core::forget_theme_overrides(path, theme)
    })
}

/// 設定の `theme_overrides.<テーマ名>` をテーマへ当てる（テーマを読んだ直後に必ず通す）。
pub fn apply_theme_overrides(theme: &mut Theme, cx: &App) {
    let Some(global) = cx.try_global::<SettingsGlobal>() else {
        return;
    };
    let pairs = global.settings().theme_override_pairs(theme.name.as_ref());
    theme_core::apply_overrides(
        theme,
        pairs
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str())),
    );
}

/// `mcp_servers.<name>.enabled` を更新して**即適用 + 永続化**する（設定画面のトグル）。
/// `set_user_value` と同じ経路（書き込み→reload→observer 発火）。次に開くセッションから効く。
pub fn set_mcp_enabled(cx: &mut App, name: &str, enabled: bool) -> anyhow::Result<()> {
    write_user_file(cx, |path| persist_mcp_enabled(path, name, enabled))
}

/// 設定を保存できなかった時のトーストの文。settings.json を読めない（手編集の途中で壊れている）
/// なら「読めないので保存しなかった」＋理由、それ以外（書き込み失敗）は「保存できなかった」＋理由。
pub fn save_failure_message(error: &anyhow::Error) -> SharedString {
    match error.downcast_ref::<UnreadableSettings>() {
        Some(unreadable) => {
            let file = match unreadable.path.parent().and_then(Path::file_name) {
                Some(folder) if folder == ".necoder" => ".necoder/settings.json".to_string(),
                _ => unreadable
                    .path
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| unreadable.path.display().to_string()),
            };
            SharedString::from(i18n::t!(
                "settings.save_unreadable",
                "file" => file,
                "reason" => &unreadable.reason
            ))
        }
        None => SharedString::from(i18n::t!(
            "settings.save_failed",
            "reason" => format!("{error:#}")
        )),
    }
}

/// このマシンで使える MCP サーバの一覧（**設定 + 他ツールからの発見**を突き合わせた結果）。
///
/// 設定画面はこれを並べてトグルし、スレッドはこれを [`acp_client::SessionPreferences`] へ渡す
/// ＝画面に出ているものと実際にエージェントへ渡るものが同じ 1 本の解決結果になる。
/// 他ツールの設定ファイルを読む（数 KB の JSON/TOML を 3 本）ので、毎フレームではなく
/// 「設定を開いた時」「セッションを起こす時」に呼ぶこと。
pub fn mcp_servers(cx: &App) -> Vec<acp_client::mcp::McpServerConfig> {
    let settings = get(cx);
    let overrides = settings
        .mcp_servers
        .iter()
        .map(|(name, setting)| (name.clone(), mcp_override(setting)))
        .collect();
    acp_client::mcp::resolve(&overrides, acp_client::mcp::discover())
}

/// 設定スキーマ（`settings_core`）を acp_client の言葉へ写す。
/// 伝送方式の解釈は他ツールの設定を読む時と**同じ 1 つの規則**に委ねる
/// （[`acp_client::mcp::transport_from_parts`]）— 同じ書き方が場所によって別の意味にならない。
fn mcp_override(setting: &McpServerSetting) -> acp_client::mcp::McpServerOverride {
    acp_client::mcp::McpServerOverride {
        enabled: setting.enabled,
        transport: acp_client::mcp::transport_from_parts(
            setting.transport.as_deref(),
            setting.command.as_deref(),
            &setting.args,
            &setting.env,
            setting.url.as_deref(),
            &setting.headers,
        ),
    }
}

/// user/project の settings.json を poll 監視し、**解決値が実際に変わった時だけ** global を更新する。
fn spawn_watcher(user_path: Option<PathBuf>, project_dir: Option<PathBuf>, cx: &mut App) {
    let project_file = project_settings_path(project_dir.as_deref());
    cx.spawn(async move |cx| {
        let mut seen_user = mtime(user_path.as_deref());
        let mut seen_project = mtime(project_file.as_deref());
        loop {
            cx.background_executor().timer(POLL_INTERVAL).await;
            let now_user = mtime(user_path.as_deref());
            let now_project = mtime(project_file.as_deref());
            if now_user == seen_user && now_project == seen_project {
                continue; // 無変化 → observer を起こさない（idle 0% を保つ）
            }
            seen_user = now_user;
            seen_project = now_project;
            // mtime は変わった。ただし**解決値が本当に変わった時だけ** update_global で observer を発火。
            // （touch や無関係な再保存で無駄に再描画しないため。）app 終了後はこの task 自体が
            // 実行されない（timer await で止まったまま drop される）ので liveness チェックは不要。
            cx.update(|cx| {
                if !cx.has_global::<SettingsGlobal>() {
                    return;
                }
                let global = cx.global::<SettingsGlobal>();
                let fresh =
                    SettingsStore::load(global.user_path.as_deref(), global.project_dir.as_deref());
                let differs = fresh.settings() != global.settings();
                if differs {
                    cx.update_global::<SettingsGlobal, _>(|global, _| global.replace_store(fresh));
                }
            });
        }
    })
    .detach();
}

/// プロジェクト設定ファイルのパス（`<project>/.necoder/settings.json`）。
fn project_settings_path(project_dir: Option<&Path>) -> Option<PathBuf> {
    Some(project_dir?.join(".necoder").join("settings.json"))
}

/// ファイルの最終更新時刻（無ければ `None`）。
fn mtime(path: Option<&Path>) -> Option<SystemTime> {
    std::fs::metadata(path?).ok()?.modified().ok()
}

/// 初回の案内の手順（UI-SPEC §12「オンボーディング」）。ビューのメモリ（settings.json に書かない）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum OnboardingStep {
    /// ① 使う AI エージェントを決める（入れる・ログインする）。
    #[default]
    Agents,
    /// ② ターミナルの `ne` コマンド。
    Command,
    /// ③ 作業するフォルダ。
    Folder,
}

impl OnboardingStep {
    const ALL: [OnboardingStep; 3] = [Self::Agents, Self::Command, Self::Folder];

    fn label(self) -> String {
        match self {
            Self::Agents => i18n::t!("settings.onboarding_step_agents"),
            Self::Command => i18n::t!("settings.onboarding_step_command"),
            Self::Folder => i18n::t!("settings.onboarding_step_folder"),
        }
    }

    fn next(self) -> Option<Self> {
        match self {
            Self::Agents => Some(Self::Command),
            Self::Command => Some(Self::Folder),
            Self::Folder => None,
        }
    }

    fn previous(self) -> Option<Self> {
        match self {
            Self::Agents => None,
            Self::Command => Some(Self::Agents),
            Self::Folder => Some(Self::Command),
        }
    }
}

/// SettingsView から workspace shell へ依頼する操作。
pub enum SettingsViewEvent {
    /// コマンドを新しいターミナルで流す（`title` はタブ名・「Codex をインストール」等）。
    RunCommand {
        command: String,
        title: String,
    },
    OnboardingCompleted,
    /// 初回の案内の ③: OS のフォルダ選択を出し、選んだフォルダをレールに足して切り替える（shell が担う）。
    PickProjectFolder,
    /// テーマ選択（外観セクション）。適用は全ビューへの波及が要るので shell（apply_theme）が担う。
    SelectTheme(theme_core::ThemeSource),
    /// user settings.json をエディタタブで開く（Window が要るので shell へ上げる）。
    OpenSettingsJson,
    /// 通知音の試聴（選んだ場でその音を鳴らす）。再生は agent_panel::sound なので shell が担う。
    /// `key` は `"sound_done"` / `"sound_waiting"` ＝場面、`value` は選ばれた設定値。
    PreviewSound {
        key: &'static str,
        value: String,
    },
    /// 設定を保存できなかった（settings.json を読めない等）・変えられなかった。文は
    /// [`save_failure_message`] か、断った理由。トーストは shell が出す。
    SaveFailed(SharedString),
    /// 書体を選ぶ（O27）。`key` は `ui_font_family` / `code_font_family` / `terminal_font_family`。
    /// 入っている書体の一覧と絞り込みは shell のピッカーが担う（窓が要る）。
    PickFont {
        key: &'static str,
    },
    /// 手元のターミナルのシェルを選ぶ（O25）。入っているシェルの一覧は shell のピッカーが担う。
    PickShell,
    /// 済んだことの知らせ（Ghostty の設定を取り込んだ等）。トーストは shell が出す。
    Notice(SharedString),
    /// URL を既定のブラウザで開く（エージェントのログインで「ブラウザが開かない時」・shell の open_url）。
    OpenUrl(String),
}

/// 設定ホームのページ（＝左ナビの 1 行。定義順がそのまま並び順・UI-SPEC §12）。
///
/// 選ばれているページは**ビューのメモリ**で、`settings.json` には書かない —
/// 「どのページを見ていたか」は設定値ではない（閉じて開き直せば [`SettingsPage::Agents`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsPage {
    Agents,
    /// 接続（issue #38 H3・`connections.rs`）。
    Connections,
    Mcp,
    Appearance,
    Remote,
    Preferences,
}

impl SettingsPage {
    /// ナビに並べる全ページ（上から順）。
    const ALL: [SettingsPage; 6] = [
        SettingsPage::Agents,
        SettingsPage::Connections,
        SettingsPage::Mcp,
        SettingsPage::Appearance,
        SettingsPage::Remote,
        SettingsPage::Preferences,
    ];

    /// ナビのラベル。**ページ本文の見出しと同じキー**を引く（目次と本文で呼び名を割らない）。
    fn heading_key(self) -> &'static str {
        match self {
            SettingsPage::Agents => "settings.agents_heading",
            SettingsPage::Connections => "settings.connections_heading",
            SettingsPage::Mcp => "settings.connectors_heading",
            SettingsPage::Appearance => "settings.appearance_heading",
            SettingsPage::Remote => "settings.remote_heading",
            SettingsPage::Preferences => "settings.prefs_heading",
        }
    }

    /// ページ本文の副題のキー（検索でページごと当てる時に見出しと一緒に読む・O27）。
    /// 副題の無いページ（見出しと中身で分かる）は `None`。説明は 1 行まで（UI-SPEC §1.5）。
    fn sub_key(self) -> Option<&'static str> {
        match self {
            // ページ名は「コネクタ」でも、「MCP」で探す人に見つかるようにする（検索にだけ使う）。
            SettingsPage::Mcp => Some("settings.mcp_heading"),
            SettingsPage::Connections => Some("settings.connections_sub"),
            SettingsPage::Remote => Some("settings.remote_sub"),
            SettingsPage::Agents | SettingsPage::Appearance | SettingsPage::Preferences => None,
        }
    }

    /// 検索で行ごとに当てるページか。行（ラベル + 副題 + コントロール）の積み重ねでできている
    /// ページだけ。一覧・QR・カードでできているページは、ページ名と副題で当てて「開く」だけ出す。
    fn searches_rows(self) -> bool {
        matches!(self, SettingsPage::Appearance | SettingsPage::Preferences)
    }
}

/// 設定の検索（O27）: 語を空白で区切り、**全部の語**がどれかの `haystacks` に含まれれば一致。
/// 大文字小文字は無視する（`Auto save` でも `auto` でも当たる）。
fn search_matches(query: &str, haystacks: &[&str]) -> bool {
    let haystack = haystacks.join("\n").to_lowercase();
    let mut words = query.split_whitespace().peekable();
    words.peek().is_some() && words.all(|word| haystack.contains(&word.to_lowercase()))
}

/// ユーザーテーマの置き場（user の settings.json と同じフォルダの `themes/`）。起動時の解決・設定画面・
/// テーマセレクタ・「自分のテーマとして保存」はどれもここだけを見る（OS ごとに置き場を食い違わせない）。
/// 設定を初期化していなければ `None`（テストは一時フォルダの settings.json の隣になる）。
pub fn user_themes_dir(cx: &App) -> Option<PathBuf> {
    let global = cx.try_global::<SettingsGlobal>()?;
    Some(global.user_path.as_ref()?.parent()?.join("themes"))
}

/// 設定ホーム。設定値の保存は自身で行い、Window/Terminal が必要な操作だけ shell へ上げる。
pub struct SettingsView {
    theme: Theme,
    /// 上書き（`theme_overrides`）を当てる前のテーマ。外観の「色を個別に変える」の見本が、
    /// テーマのデフォルトの色をここから引く。
    theme_base: Theme,
    accent: Hsla,
    auth_states: Vec<acp_client::AgentAuthState>,
    /// このマシンの事実（PATH・入れてある版・ログインの跡・`acp_client::readiness`）。CLI の調査と一緒に
    /// 背景で読む（`None` = まだ読んでいない）。
    local_facts: Option<acp_client::readiness::HostFacts>,
    /// AI エージェントのページで選べる SSH 先（この窓で開いている SSH のプロジェクトの接続先）。
    agent_hosts: Vec<AgentHost>,
    /// AI エージェントのページで見ているホストの id（`None` = このマシン・ビューのメモリ）。
    agent_host: Option<SharedString>,
    /// SSH 先ごとの事実（id → 読み具合）。
    remote_facts: std::collections::HashMap<SharedString, RemoteFacts>,
    agent_host_generation: u64,
    /// AI エージェントのページで開いている行（エージェントの id・1 つだけ・ビューのメモリ）。
    expanded_agent: Option<SharedString>,
    /// 準備中の行で「詳細設定」（役割・起動方法・コマンド）まで開いているか（ビューのメモリ）。
    agent_advanced_open: bool,
    /// 「ほかの AI エージェント」（Claude Code / Codex 以外で、まだ準備していない物）を出しているか。
    show_more_agents: bool,
    /// 「インストール」「ログイン」を裏で進めている途中の様子（エージェントの id ごと・ビューのメモリ）。
    agent_jobs: std::collections::BTreeMap<String, agent_setup::AgentJob>,
    /// 途中の様子を描き直す見張りが回っているか（1 本だけ）。
    agent_job_ticker: bool,
    checking_agents: bool,
    availability_generation: u64,
    /// 導入/ログインボタン押下後の変化見張り中フラグ（agent ごと・多重起動防止）。
    watching_agents: Vec<bool>,
    /// vendor CLI の調査を次の描画で 1 回蹴る（[`Self::refresh_availability`] が立て、render が倒す）。
    /// **調査は実 CLI を起動する**（`probe_acp_session`）ので、開かれてもいない設定ホームのために
    /// 子プロセスを撒かない。設定ホームが実際に描かれた時だけ走らせるための 1 bit。
    availability_pending: bool,
    /// 外観セクションに並べるテーマ一覧（組み込み + 同梱 + ユーザー JSON）。
    /// 描画毎の fs 走査を避けてキャッシュし、設定を開き直すたび [`Self::refresh_availability`] で更新。
    themes: Vec<(SharedString, theme_core::ThemeSource)>,
    /// 表示中のページ（左ナビの選択）。永続化しない（[`SettingsPage`]）。
    page: SettingsPage,
    /// 外観 › テーマの「色を個別に変える」を開いているか（ビューのメモリ）。
    theme_details_open: bool,
    /// 「色を個別に変える」で色を編んでいるトークン（1 つだけ・`theme_colors`）。
    color_editor: Option<theme_colors::ColorEditor>,
    /// 「自分のテーマとして保存」の名前の入力（開いている間だけ）。
    theme_save: Option<theme_colors::ThemeSaveForm>,
    /// 右のページのスクロール。撮影用の命令が一覧の下（保存の入力）まで送るのに使う。
    page_scroll: gpui::ScrollHandle,
    /// MCP サーバの一覧（設定 + 他ツールからの発見）。描画毎に 3 本のファイルを読まないよう
    /// キャッシュし、設定を開き直すたび / トグルするたびに [`Self::refresh_availability`] で更新。
    mcp_servers: Vec<acp_client::mcp::McpServerConfig>,
    /// MCP ページの絞り込み: 出所（`None` = すべて）。
    mcp_filter_source: Option<acp_client::mcp::McpSource>,
    /// MCP ページの絞り込み: 有効なものだけ表示する。
    mcp_filter_enabled_only: bool,
    /// エージェントごとのアカウントのフォルダ名（`acp_client::AGENTS` と同じ並び・O14）。
    /// 描画ごとに fs を読まないよう、開き直すたび / 作るたびに [`Self::refresh_lists`] で読む。
    accounts: Vec<Vec<String>>,
    /// 起動の上書きを編んでいるダイアログ（O16・`agent_launch`）。
    launch_editor: Option<agent_launch::LaunchEditor>,
    /// 「エージェントを追加」のダイアログ（H2・`add_agent`）。
    add_agent: Option<add_agent::AddAgentDialog>,
    /// 「コネクタ」ページのサービス一覧と詳細（`connectors_page`）。
    connectors: connectors_page::ConnectorsState,
    /// 接続を足す / 変えるダイアログ（issue #38 H3・`connections`）。
    connection_editor: Option<connections::ConnectionEditor>,
    /// 接続ごとのキーの有無（キーチェーンを中身を読まずに引いた結果）。描画でキーチェーンを引かない
    /// よう、開き直すたび / 書くたびに背景で読む（[`Self::refresh_connection_keys`]）。
    connection_keys: std::collections::BTreeMap<String, connections::KeyState>,
    connection_keys_generation: u64,
    /// ACP レジストリの手元の写し（足したエージェントの状態・追加の画面に使う）。描画のたびに
    /// ファイルを読まないよう、開き直すたびに [`Self::refresh_lists`] で読む。
    registry: Option<std::sync::Arc<acp_client::registry::Registry>>,
    /// 足したエージェントの落とした binary の置き場（`external_agents/binary`・外す時に消す先）。
    /// テストは一時フォルダへ差し替える（本物のデータの置き場に触らない）。
    agent_binary_root: Option<PathBuf>,
    /// Ghostty の設定ファイルがあるか（初回の画面で「Ghostty から取り込む」を出すか・O45 H14）。
    /// 描画で fs を見ないよう、[`Self::refresh_lists`] で見て持っておく。
    ghostty_config_present: bool,
    /// ターミナル用 `ne` シム（cli_shim crate）の設置状態。`Some(実体パス)` = 設置済み。
    /// Windows は necoder が入れない（インストーラが `ne.cmd` を PATH に置く）ので、PATH の `ne` の場所。
    cli_shim_target: Option<PathBuf>,
    /// 初回の案内の今の手順。
    pub(crate) onboarding_step: OnboardingStep,
    /// 初回の案内の ③ に出す今のフォルダ（shell が描くたびに渡す・ローカルのプロジェクトの根）。
    onboarding_folder: Option<PathBuf>,
    /// `ne` シムの設置/削除を実行中（連打防止・「実行中…」表示）。
    cli_shim_busy: bool,
    /// `ne` シムの直近の失敗（管理者ダイアログのキャンセル等）。行の下に赤字で出す。
    cli_shim_error: Option<SharedString>,
    remote_pairing: Option<remote::Pairing>,
    remote_busy: bool,
    remote_error: Option<SharedString>,
    remote_generation: u64,
    remote_devices: remote::DeviceList,
    /// Skills 節の中身（skill 置き場の走査結果と necoder の skill の状態）。`None` = まだ読んでいない。
    /// 他人の置き場を数十個読むので背景で読み、描画はこのキャッシュだけを見る。
    skills: Option<SkillsSnapshot>,
    /// 一覧に含めるプロジェクト（アクティブなローカルのプロジェクトの根）。workspace が開く前に渡す。
    skills_project: Option<PathBuf>,
    /// necoder の skill を置いている最中（連打防止・「実行中…」表示）。
    skills_busy: bool,
    /// 直近の設置の失敗。行の下に出す。
    skills_error: Option<SharedString>,
    skills_generation: u64,
    /// 設定の検索欄（O27）。打つと右の面が全ページの一致した行になる。
    search: Entity<EditorView>,
    /// 検索語の写し（空白だけ = 検索していない＝普段のページ表示）。
    search_query: String,
    /// 検索中の描画で一致した行を数える。ページごとに 0 へ戻し、0 件のページは出さない。
    search_hits: Cell<usize>,
    _search_subscription: gpui::Subscription,
    #[cfg(feature = "remote-preview")]
    remote_preview_only: bool,
}

/// Skills 節に出すもの（背景で 1 度に読む）。
#[derive(Clone)]
struct SkillsSnapshot {
    /// 表示で `~/…` に縮めるためのホーム。
    home: PathBuf,
    skills: Vec<agent_skills::SkillEntry>,
    /// front matter が壊れていて一覧から外した数。
    skipped: usize,
    /// necoder の skill の置き場（`--agent` 省略時と同じ入れ先）ごとの状態。
    placements: Vec<agent_skills::StubPlacement>,
}

/// necoder の skill の行に出す操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NecoderSkillAction {
    /// necoder が書いた古い版がある（「更新があります」+ 更新する）。無い置き場があれば一緒に置く。
    Update,
    /// 置いていない置き場がある（入れる）。
    Install,
    /// どの置き場も最新（インストール済み）。
    Installed,
    /// 出す操作が無い（人が書いた SKILL.md だけ・読めない等。注記だけを出す）。
    Nothing,
}

/// 置き場ごとの状態から行の操作を決める（読めなかった置き場は `states` に入れない）。
fn necoder_skill_action(states: &[agent_skills::StubState]) -> NecoderSkillAction {
    use agent_skills::StubState;
    if states.contains(&StubState::Outdated) {
        NecoderSkillAction::Update
    } else if states.contains(&StubState::Missing) {
        NecoderSkillAction::Install
    } else if !states.is_empty() && states.iter().all(|state| *state == StubState::Current) {
        NecoderSkillAction::Installed
    } else {
        NecoderSkillAction::Nothing
    }
}

/// Skills 節の中身を読む（背景スレッドから）。ホームが分からなければ `None`。
fn load_skills(project: Option<&Path>) -> Option<SkillsSnapshot> {
    let home = agent_skills::default_home()?;
    let scan = agent_skills::scan(&agent_skills::skill_roots(&home, project));
    let placements = match cli_shim::current_binary() {
        Ok(binary) => agent_skills::user_stub_placements(
            &home,
            &agent_skills::default_agents(&home),
            &agent_skills::stub_skill_md(&binary),
        ),
        Err(error) => {
            eprintln!("necoder の skill の状態を確かめられない: {error:#}");
            Vec::new()
        }
    };
    Some(SkillsSnapshot {
        home,
        skills: scan.skills,
        skipped: scan.skipped.len(),
        placements,
    })
}

impl SettingsView {
    pub fn new(theme: Theme, accent: Hsla, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| EditorView::plain(theme.clone(), accent, true, cx));
        let search_subscription = cx.observe(&search, |view, search, cx| {
            let query = search.read(cx).plain_text();
            if view.search_query != query {
                view.search_query = query;
                cx.notify();
            }
        });
        let mut view = Self {
            theme_base: theme.clone(),
            theme,
            accent,
            auth_states: vec![acp_client::AgentAuthState::SignedOut; acp_client::AGENTS.len()],
            local_facts: None,
            agent_hosts: Vec::new(),
            agent_host: None,
            remote_facts: std::collections::HashMap::new(),
            agent_host_generation: 0,
            expanded_agent: None,
            agent_advanced_open: false,
            show_more_agents: false,
            agent_jobs: std::collections::BTreeMap::new(),
            agent_job_ticker: false,
            theme_details_open: false,
            color_editor: None,
            theme_save: None,
            page_scroll: gpui::ScrollHandle::new(),
            checking_agents: true,
            availability_generation: 0,
            watching_agents: vec![false; acp_client::AGENTS.len()],
            availability_pending: false,
            themes: theme_core::available_themes(user_themes_dir(cx).as_deref()),
            page: SettingsPage::Agents,
            mcp_servers: Vec::new(),
            mcp_filter_source: None,
            mcp_filter_enabled_only: false,
            accounts: Vec::new(),
            launch_editor: None,
            add_agent: None,
            connectors: connectors_page::ConnectorsState::default(),
            connection_editor: None,
            connection_keys: std::collections::BTreeMap::new(),
            connection_keys_generation: 0,
            registry: None,
            agent_binary_root: acp_client::deploy::binary_root(),
            ghostty_config_present: false,
            cli_shim_target: None,
            onboarding_step: OnboardingStep::default(),
            onboarding_folder: None,
            cli_shim_busy: false,
            cli_shim_error: None,
            remote_pairing: None,
            remote_busy: false,
            remote_error: None,
            remote_generation: 0,
            remote_devices: remote::DeviceList::default(),
            skills: None,
            skills_project: None,
            skills_busy: false,
            skills_error: None,
            skills_generation: 0,
            search,
            search_query: String::new(),
            search_hits: Cell::new(0),
            _search_subscription: search_subscription,
            #[cfg(feature = "remote-preview")]
            remote_preview_only: false,
        };
        view.refresh_availability(cx);
        view
    }

    /// 検索しているか（検索語が空白以外を含む）。
    fn searching(&self) -> bool {
        !self.search_query.trim().is_empty()
    }

    /// 検索中なら、この行が検索語に当たるかを見て、当たれば数える。検索していなければ常に出す。
    /// `keywords` はラベル・副題に加えて当てる語（settings.json のキー・選択肢の名前）。
    fn search_admits(&self, keywords: &[&str], label: &str, sub: Option<&str>) -> bool {
        if !self.searching() {
            return true;
        }
        let mut haystacks = vec![label, sub.unwrap_or("")];
        haystacks.extend_from_slice(keywords);
        let admitted = search_matches(&self.search_query, &haystacks);
        if admitted {
            self.search_hits.set(self.search_hits.get() + 1);
        }
        admitted
    }

    /// 検索を消す（✕・ページを選んだ時）。
    fn clear_search(&mut self, cx: &mut Context<Self>) {
        self.search
            .update(cx, |search, cx| search.set_plain_text("", cx));
        self.search_query.clear();
        cx.notify();
    }

    /// 検索結果やナビからページを開く。検索中なら検索を消してそのページへ。
    fn open_page(&mut self, page: SettingsPage, cx: &mut Context<Self>) {
        if self.searching() {
            self.clear_search(cx);
        }
        self.select_page(page, cx);
    }

    /// 窓のテーマ（上書きを当てたもの・当てる前のもの）とアクセントを受け取る（毎描画）。
    /// 初回の案内の ③ に出すフォルダ（shell が今のプロジェクトを渡す）。
    pub fn set_onboarding_folder(&mut self, folder: Option<PathBuf>) {
        self.onboarding_folder = folder;
    }

    pub fn set_visuals(&mut self, theme: Theme, theme_base: Theme, accent: Hsla) {
        // 別のテーマに切り替わったら、前のテーマの色を編んでいたピッカーは閉じる。
        if theme.name != self.theme.name {
            self.color_editor = None;
            self.theme_save = None;
        }
        self.theme = theme;
        self.theme_base = theme_base;
        self.accent = accent;
    }

    /// テーマ / MCP の一覧を読み直す（同期・fs のみ）。描画毎の fs 走査を避けるキャッシュの更新。
    fn refresh_lists(&mut self, cx: &mut Context<Self>) {
        self.themes = theme_core::available_themes(user_themes_dir(cx).as_deref());
        self.mcp_servers = mcp_servers(cx);
        self.accounts = acp_client::AGENTS
            .iter()
            .map(|agent| {
                settings_core::accounts_root(agent.id)
                    .map(|root| settings_core::list_accounts(&root))
                    .unwrap_or_default()
            })
            .collect();
        self.ghostty_config_present = settings_core::ghostty::config_candidates()
            .iter()
            .any(|path| path.is_file());
        self.registry = acp_client::registry::load_cached().map(std::sync::Arc::new);
        self.refresh_connection_keys(cx);
    }

    // ── アカウント切替（O14）─────────────────────────────────────────────────────

    /// このエージェントで使うアカウントを選ぶ（`None` = 既定のアカウント＝環境変数を消す）。
    /// 効くのは次に起動するエージェントから（動いているスレッドは今のアカウントのまま）。
    fn use_account(
        &mut self,
        agent_id: &'static str,
        account: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(var) = settings_core::account_env_var(agent_id) else {
            return;
        };
        let directory = account
            .and_then(|name| settings_core::accounts_root(agent_id).map(|root| root.join(name)));
        let value = directory
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned());
        let result = set_agent_server_env(cx, agent_id, var, value.as_deref());
        self.report_save(result, cx);
        cx.notify();
    }

    /// ＋ 新しいアカウント: 置き場に空のフォルダを作って選び、公式 CLI のログインをターミナルで流す。
    fn add_account(&mut self, agent_index: usize, cx: &mut Context<Self>) {
        let Some(agent) = acp_client::AGENTS.get(agent_index) else {
            return;
        };
        let Some(root) = settings_core::accounts_root(agent.id) else {
            return;
        };
        let existing = self.accounts.get(agent_index).cloned().unwrap_or_default();
        let name = settings_core::next_account_name(&existing);
        let directory = root.join(&name);
        if let Err(error) = std::fs::create_dir_all(&directory) {
            cx.emit(SettingsViewEvent::SaveFailed(SharedString::from(format!(
                "{}: {error}",
                directory.display()
            ))));
            return;
        }
        self.refresh_lists(cx);
        self.use_account(agent.id, Some(name), cx);
        self.login_account(agent_index, &directory, cx);
    }

    /// 選んだアカウントのフォルダで公式 CLI のログインを流す（ターミナル・資格情報は CLI が自分で扱う）。
    fn login_account(&mut self, agent_index: usize, directory: &Path, cx: &mut Context<Self>) {
        let Some(agent) = acp_client::AGENTS.get(agent_index) else {
            return;
        };
        let (Some(var), Some(login)) = (
            settings_core::account_env_var(agent.id),
            agent.login_command(),
        ) else {
            return;
        };
        self.watch_agent_progress(agent_index, cx);
        cx.emit(SettingsViewEvent::RunCommand {
            command: account_login_command(var, directory, login),
            title: i18n::t!("settings.agent_terminal_login", "name" => agent.label),
        });
    }

    /// 設定ホームを開く / 開き直す時に呼ぶ。一覧はここで即座に読み直し（`themes/` に JSON を足した
    /// 直後も反映される）、**vendor CLI の調査は次の描画に予約する**（[`Self::availability_pending`]）。
    /// 調査は実 CLI を起動するので「開いた」ではなく「描かれた」を合図にする。
    pub fn refresh_availability(&mut self, cx: &mut Context<Self>) {
        self.refresh_lists(cx);
        self.checking_agents = true;
        self.availability_pending = true;
        cx.notify();
    }

    /// 予約済みの vendor CLI 調査を 1 回だけ走らせる（render から。最新世代だけを反映する）。
    /// 同じ背景で、AI エージェントのページの「このマシンの事実」（PATH・入れてある版・ログインの跡）も読む。
    /// SSH 先を見ていれば、それも読み直す（描かれた時だけ・開いていない設定のために繋がない）。
    fn probe_availability(&mut self, cx: &mut Context<Self>) {
        self.availability_pending = false;
        // skill の置き場も「描かれた」を合図に読み直す（開かれていない設定のために fs を歩かない）。
        self.refresh_skills(cx);
        self.refresh_agent_host(cx);
        self.availability_generation = self.availability_generation.wrapping_add(1);
        let generation = self.availability_generation;
        let settings = get(cx);
        let disabled: Vec<String> = acp_client::AGENTS
            .iter()
            .map(|agent| agent.id.to_string())
            .filter(|id| !settings.agent_enabled(id))
            .collect();
        let agents = agent_catalog(cx).agents();
        let overrides = agents_page::builtin_overrides(&settings);
        let registry = self.registry.clone();
        cx.spawn(async move |view, cx| {
            let (auth_states, shim_target, facts) = cx
                .background_executor()
                .spawn(async move {
                    // Windows: 起動後に入れた node / claude をここで拾う（再起動しなくても「再確認」で進む）。
                    host::refresh_search_path();
                    let cwd =
                        std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
                    let auth_states = acp_client::refresh_agent_auth_states(cwd, &disabled).await;
                    let facts = acp_client::readiness::local_facts(
                        &agents,
                        &overrides,
                        registry.as_deref(),
                    );
                    // Windows の `ne` はインストーラが置く `ne.cmd`（necoder は入れない）。PATH で探す。
                    let shim_target = if cfg!(windows) {
                        host::find_in_path(cli_shim::COMMAND_NAME)
                    } else {
                        cli_shim::installed_target()
                    };
                    (auth_states, shim_target, facts)
                })
                .await;
            let applied = view.update(cx, |view, cx| {
                if view.availability_generation == generation {
                    view.auth_states = auth_states;
                    view.cli_shim_target = shim_target;
                    view.local_facts = Some(facts);
                    view.checking_agents = false;
                    cx.notify();
                }
            });
            if let Err(error) = applied {
                eprintln!("エージェントの状態を画面へ返せない: {error:#}");
            }
        })
        .detach();
    }

    /// 導入/ログイン後の反映ラグ対策。ボタン押下後だけ 1 秒間隔の軽量チェック
    /// （PATH/資格情報ファイルの stat のみ・子プロセス無し）を回し、変化を検知した瞬間に
    /// [`Self::refresh_availability`] へ切り替える。設定を開き直さなくても「利用可能」まで進む。
    fn watch_agent_progress(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(agent) = acp_client::AGENTS.get(index) else {
            return;
        };
        if self.watching_agents.get(index).copied().unwrap_or(true) {
            return; // 既に見張り中（ボタン連打・導入とログインの重複起動を防ぐ）
        }
        self.watching_agents[index] = true;
        // node も見る: ネイティブ版 claude が在って足りないのが Node.js だけの時、node を入れても
        // CLI / ログインは変わらないので、これが無いと反映されない（#69）。
        // uv も同じ（Kimi は uv で入れる・準備の手順の 1 つ目）。
        let probe = move || {
            (
                agent.cli_installed(),
                agent.configured_auth_state(),
                host::find_in_path("node").is_some(),
                host::find_in_path("uv").is_some(),
            )
        };
        let baseline = probe();
        cx.spawn(async move |view, cx| {
            // npm 導入は数分掛かり得るので 10 分まで見張る（stat 数回/秒＝実質タダ）。
            let mut changed = false;
            for _ in 0..600 {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let current = cx
                    .background_executor()
                    .spawn(async move {
                        // 導入でシステム / ユーザー PATH が伸びても、このプロセスの PATH は古いまま（Windows）。
                        host::refresh_search_path();
                        probe()
                    })
                    .await;
                if current != baseline {
                    changed = true;
                    break;
                }
            }
            let _ = view.update(cx, |view, cx| {
                if let Some(flag) = view.watching_agents.get_mut(index) {
                    *flag = false;
                }
                if changed {
                    view.refresh_availability(cx);
                }
            });
        })
        .detach();
    }

    /// 設定の保存結果を見る。失敗は shell にトーストを頼む（黙って捨てない）。
    fn report_save(&mut self, result: anyhow::Result<()>, cx: &mut Context<Self>) {
        if let Err(error) = result {
            cx.emit(SettingsViewEvent::SaveFailed(save_failure_message(&error)));
        }
    }

    fn set_default_agent(&mut self, label: &str, cx: &mut Context<Self>) {
        let result = set_user_value(
            cx,
            "default_agent",
            serde_json::Value::String(label.to_string()),
        );
        self.report_save(result, cx);
        cx.notify();
    }

    /// `AGENTS[agent_index]` を使うに入れる（既に入っていれば何もしない）。準備のボタンを押した時用。
    pub(crate) fn enable_agent(&mut self, agent_index: usize, cx: &mut Context<Self>) {
        let Some(agent) = acp_client::AGENTS.get(agent_index) else {
            return;
        };
        self.enable_agent_id(agent.id, cx);
    }

    /// [`Self::enable_agent`] の id 版（裏で入れる・裏でログインする時用）。
    pub(crate) fn enable_agent_id(&mut self, agent_id: &str, cx: &mut Context<Self>) {
        let settings = get(cx);
        if settings.agent_enabled(agent_id) {
            return;
        }
        let next = toggled_enabled_agents(&settings.enabled_agents, agent_id);
        let result = set_user_value(cx, "enabled_agents", serde_json::json!(next));
        self.report_save(result, cx);
        cx.notify();
    }

    /// エージェントを使う / 使わない（O16）。使うに戻したら、その 1 つもログインを確かめ直す
    /// （使わない間は確かめていない）。**どれでも・全部でも使わないにできる** — 既定のエージェントは
    /// 使うエージェントから選び直され（[`resolve_default_agent`]）、Captain だった物は任命を解く
    /// （[`releases_captain`]）。
    fn toggle_agent_enabled(&mut self, agent_id: &str, cx: &mut Context<Self>) {
        let settings = get(cx);
        let next = toggled_enabled_agents(&settings.enabled_agents, agent_id);
        let enabling = next.iter().any(|id| id == agent_id);
        let release = !enabling && releases_captain(&settings, &agent_catalog(cx), agent_id);
        let result = set_user_value(cx, "enabled_agents", serde_json::json!(next));
        let saved = result.is_ok();
        self.report_save(result, cx);
        if saved && release {
            self.release_captain(cx);
        }
        if enabling {
            self.refresh_availability(cx);
        }
        cx.notify();
    }

    /// Captain の任命を解いて知らせる（Captain のエージェントを使わないにした・外した時）。
    pub(crate) fn release_captain(&mut self, cx: &mut Context<Self>) {
        let Some(label) = get(cx).captain_agent else {
            return;
        };
        let result = set_user_value(cx, "captain_agent", serde_json::Value::Null);
        let saved = result.is_ok();
        self.report_save(result, cx);
        if saved {
            cx.emit(SettingsViewEvent::Notice(SharedString::from(i18n::t!(
                "settings.captain_released",
                "agent" => label
            ))));
        }
    }

    /// Captain の任命 / 解任（FLEET-V2 §5.7）。同じエージェントをもう一度押すと解任（`null`）。
    /// 任命は人の明示操作に限る（既定ドリフト禁止・DECISIONS §8）ので、既定エージェントとは連動させない。
    fn toggle_captain(&mut self, label: &str, current: Option<&str>, cx: &mut Context<Self>) {
        let result = set_user_value(cx, "captain_agent", next_captain_value(label, current));
        self.report_save(result, cx);
        cx.notify();
    }

    /// 「AI エージェント」ページを開いた状態にする（Fleet の Captain 行「任命する」の行き先）。
    pub fn show_agents_page(&mut self, cx: &mut Context<Self>) {
        self.select_page(SettingsPage::Agents, cx);
    }

    /// 初回の案内の 1 枚（UI-SPEC §12「オンボーディング」）: 頭（ようこそ + 手順の列）→ 今の手順の中身 →
    /// 下のボタン（戻る / 次へ・これで始める）。
    fn onboarding_body(&self, settings: &Settings, cx: &mut Context<Self>) -> Div {
        let theme = self.theme.clone();
        let accent = self.accent;
        let step = self.onboarding_step;
        let note = |text: String| {
            div()
                .text_size(px(11.5))
                .text_color(theme.fg2)
                .child(SharedString::from(text))
        };
        // 手順の列: 済み = ✓（bg3）・今 = 番号（枠 fg1）+ 太字・先 = 番号（枠 border）。押せない。
        let mut steps = div().flex().flex_wrap().items_center().gap(px(16.));
        let current = OnboardingStep::ALL
            .iter()
            .position(|candidate| *candidate == step)
            .unwrap_or(0);
        for (position, candidate) in OnboardingStep::ALL.iter().enumerate() {
            let done = position < current;
            let active = position == current;
            let mark = div()
                .size(px(18.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .text_size(px(10.5))
                .when(done, |mark| {
                    mark.bg(theme.bg3).text_color(theme.fg2).child("✓")
                })
                .when(!done, |mark| {
                    mark.border_1()
                        .border_color(if active { theme.fg1 } else { theme.border })
                        .text_color(if active { theme.fg0 } else { theme.fg2 })
                        .child(SharedString::from((position + 1).to_string()))
                });
            steps = steps.child(
                div().flex().items_center().gap(px(6.)).child(mark).child(
                    div()
                        .text_size(px(11.5))
                        .text_color(if active { theme.fg0 } else { theme.fg2 })
                        .when(active, |label| label.font_weight(FontWeight::SEMIBOLD))
                        .child(SharedString::from(candidate.label())),
                ),
            );
        }
        let content = match step {
            OnboardingStep::Agents => div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(note(i18n::t!("settings.onboarding_agents_note")))
                // 見出しは一覧が持つ（「使える AI エージェント」/「準備すると使える AI エージェント」）。
                .child(self.agents_list(settings, false, cx))
                // Ghostty を使っていれば、ターミナルの書体・配色をここで持ってこられる（O45・H14）。
                .when(self.ghostty_config_present, |body| {
                    body.child(self.ghostty_import_row(cx))
                }),
            // mac / Linux は設定のページと同じ行（見出しと説明はその行が持つ）。Windows は在るかだけ。
            OnboardingStep::Command if cli_shim::supported() => self.cli_section(cx),
            OnboardingStep::Command => div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(note(i18n::t!("settings.onboarding_command_note")))
                .child(self.windows_command_row()),
            OnboardingStep::Folder => {
                let folder =
                    match &self.onboarding_folder {
                        Some(path) => div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg0)
                                    .child(SharedString::from(
                                        path.file_name()
                                            .map(|name| name.to_string_lossy().to_string())
                                            .unwrap_or_else(|| path.display().to_string()),
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme.fg2)
                                    .child(SharedString::from(path.display().to_string())),
                            ),
                        None => div().text_size(px(12.)).text_color(theme.fg2).child(
                            SharedString::from(i18n::t!("settings.onboarding_folder_none")),
                        ),
                    };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(note(i18n::t!("settings.onboarding_folder_note")))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .px(px(12.))
                            .py(px(10.))
                            .rounded(px(9.))
                            .bg(theme.bg2)
                            .border_1()
                            .border_color(theme.border)
                            .child(div().flex_1().min_w_0().child(folder))
                            .child(
                                div()
                                    .id("onboarding-pick-folder")
                                    .flex_none()
                                    .h(px(26.))
                                    .px(px(10.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(theme.border)
                                    .text_size(px(11.5))
                                    .text_color(theme.fg0)
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme.bg3))
                                    .child(SharedString::from(i18n::t!(
                                        "settings.onboarding_pick_folder"
                                    )))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|_view, _, _window, cx| {
                                            cx.emit(SettingsViewEvent::PickProjectFolder);
                                        }),
                                    ),
                            ),
                    )
            }
        };
        // 主のボタン: 進めば何かが手に入る時は accent 地、何も無いまま進む時は枠（押せるが勧めない）。
        let any_enabled = agent_catalog(cx)
            .agents()
            .iter()
            .any(|agent| settings.agent_enabled(agent.id()));
        let (primary_text, emphasized) = match step {
            OnboardingStep::Agents if any_enabled => (i18n::t!("settings.onboarding_next"), true),
            OnboardingStep::Agents => (i18n::t!("settings.onboarding_next_without_ai"), false),
            OnboardingStep::Command => (i18n::t!("settings.onboarding_next"), true),
            OnboardingStep::Folder if self.onboarding_folder.is_some() => {
                (i18n::t!("settings.get_started"), true)
            }
            OnboardingStep::Folder => (i18n::t!("settings.onboarding_start_without_folder"), false),
        };
        let primary = div()
            .id("onboarding-start")
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .h(px(38.))
            .rounded(px(8.))
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .when(emphasized, |button| {
                button
                    .bg(accent)
                    .text_color(theme.bg0)
                    .hover(|style| style.bg(accent.alpha(0.85)))
            })
            .when(!emphasized, |button| {
                button
                    .border_1()
                    .border_color(theme.border)
                    .text_color(theme.fg1)
                    .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
            })
            .child(SharedString::from(primary_text))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, _, _window, cx| view.advance_onboarding(cx)),
            );
        let footer = div()
            .flex()
            .items_center()
            .gap(px(16.))
            .when(step.previous().is_some(), |footer| {
                footer.child(
                    div()
                        .id("onboarding-back")
                        .flex_none()
                        .text_size(px(12.))
                        .text_color(theme.fg2)
                        .cursor_pointer()
                        .hover(|style| style.text_color(theme.fg0))
                        .child(SharedString::from(i18n::t!("settings.onboarding_back")))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|view, _, _window, cx| {
                                if let Some(previous) = view.onboarding_step.previous() {
                                    view.onboarding_step = previous;
                                    cx.notify();
                                }
                            }),
                        ),
                )
            })
            .child(primary);
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .w_full()
            .max_w(px(680.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg0)
                            .child(SharedString::from(i18n::t!("settings.welcome_title"))),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme.fg2)
                            .child(SharedString::from(i18n::t!("settings.welcome_sub"))),
                    ),
            )
            .child(steps)
            .child(content)
            .child(footer)
    }

    /// Windows の ② の行: necoder は `ne` を入れない（インストーラが `ne.cmd` を PATH に置く）ので、
    /// 在るかだけを見せる。
    fn windows_command_row(&self) -> Div {
        let theme = self.theme.clone();
        let accent = self.accent;
        let status = if self.cli_shim_target.is_some() {
            div()
                .px(px(8.))
                .py(px(3.))
                .rounded(px(5.))
                .bg(accent.alpha(0.16))
                .text_size(px(11.))
                .text_color(accent)
                .child(SharedString::from(i18n::t!("settings.cli_installed_chip")))
        } else {
            div()
                .text_size(px(11.))
                .text_color(theme.fg1)
                .child(SharedString::from(i18n::t!(
                    "settings.onboarding_command_windows_missing"
                )))
        };
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(12.))
            .py(px(10.))
            .rounded(px(9.))
            .bg(theme.bg2)
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg0)
                    .child(SharedString::from(i18n::t!("settings.cli_row_label"))),
            )
            .child(status)
    }

    /// 初回の案内を 1 つ進める（最後の手順なら終える）。
    pub(crate) fn advance_onboarding(&mut self, cx: &mut Context<Self>) {
        match self.onboarding_step.next() {
            Some(next) => {
                self.onboarding_step = next;
                cx.notify();
            }
            None => self.finish_onboarding(cx),
        }
    }

    fn finish_onboarding(&mut self, cx: &mut Context<Self>) {
        let result = set_user_value(cx, "onboarded", serde_json::Value::Bool(true));
        self.report_save(result, cx);
        cx.emit(SettingsViewEvent::OnboardingCompleted);
        cx.notify();
    }

    // ── コマンドライン（`ne` シム・cli_shim crate）───────────────────────────────

    /// `ne` シムの設置/削除を背景で実行する。/usr/local/bin に書けない時は cli_shim が
    /// 管理者ダイアログ（osascript）へ倒す＝UI スレッドは待たない。結果で行の状態を更新。
    fn run_cli_shim_action(&mut self, install: bool, cx: &mut Context<Self>) {
        if self.cli_shim_busy {
            return; // 連打防止（ダイアログの多重表示を防ぐ）
        }
        // Dev.app の `ne` は常用の necoder の `ne` と同じ /usr/local/bin を指すので、設置も削除もしない。
        if paths::is_dev_bundle() {
            self.cli_shim_error = Some(i18n::t!("settings.dev_bundle_shared_install").into());
            cx.notify();
            return;
        }
        self.cli_shim_busy = true;
        self.cli_shim_error = None;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let prompt = if install {
                i18n::t!("settings.cli_admin_prompt")
            } else {
                i18n::t!("settings.cli_admin_prompt_remove")
            };
            let result = cx
                .background_executor()
                .spawn(async move {
                    if install {
                        let binary = cli_shim::current_binary()?;
                        cli_shim::install_with_admin_prompt(&binary, &prompt)?;
                    } else {
                        cli_shim::uninstall_with_admin_prompt(&prompt)?;
                    }
                    Ok::<_, anyhow::Error>(cli_shim::installed_target())
                })
                .await;
            let _ = view.update(cx, |view, cx| {
                view.cli_shim_busy = false;
                match result {
                    Ok(target) => view.cli_shim_target = target,
                    Err(error) => {
                        view.cli_shim_error = Some(SharedString::from(format!("{error:#}")))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 「コマンドライン」セクション。`ne <パス>` シムの状態表示と設置/削除
    /// （VSCode の「Shell Command: Install 'code' command in PATH」相当・設置先は mac が /usr/local/bin・Linux が ~/.local/bin）。
    fn cli_section(&self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme.clone();
        let accent = self.accent;
        let shim_path = cli_shim::shim_path().display().to_string();
        let sub = match &self.cli_shim_target {
            Some(target) => i18n::t!(
                "settings.cli_row_sub_installed",
                "path" => shim_path,
                "target" => target.display()
            ),
            None => i18n::t!("settings.cli_row_sub_missing", "path" => shim_path),
        };
        let action_button = |id: &'static str, text: String, install: bool| {
            div()
                .id(id)
                .px(px(8.))
                .py(px(3.))
                .rounded(px(5.))
                .border_1()
                .border_color(theme.border)
                .text_size(px(11.))
                .text_color(theme.fg1)
                .cursor_pointer()
                .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                .child(SharedString::from(text))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, _, _window, cx| view.run_cli_shim_action(install, cx)),
                )
        };
        let control = if self.cli_shim_busy || self.checking_agents {
            div()
                .text_size(px(11.))
                .text_color(theme.fg2)
                .child(SharedString::from(i18n::t!("settings.cli_busy")))
                .into_any_element()
        } else if self.cli_shim_target.is_some() {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(5.))
                        .bg(accent.alpha(0.16))
                        .text_size(px(11.))
                        .text_color(accent)
                        .child(SharedString::from(i18n::t!("settings.cli_installed_chip"))),
                )
                .child(action_button(
                    "cli-shim-uninstall",
                    i18n::t!("settings.cli_uninstall_button"),
                    false,
                ))
                .into_any_element()
        } else {
            action_button(
                "cli-shim-install",
                i18n::t!("settings.cli_install_button"),
                true,
            )
            .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg1)
                            .child(SharedString::from(i18n::t!("settings.cli_heading"))),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.fg2)
                            .child(SharedString::from(i18n::t!("settings.cli_sub"))),
                    ),
            )
            .child(self.pref_row(i18n::t!("settings.cli_row_label"), Some(sub), control))
            // Linux の `~/.local/bin` はログイン時に無かったと PATH に入っていない（cli_shim::shim_dir_on_path）。
            // mac は Finder 起動だと PATH が launchd の 4 つだけのことがあり、「ログインし直す」は当たらないので出さない。
            .when(
                cfg!(target_os = "linux")
                    && self.cli_shim_target.is_some()
                    && !cli_shim::shim_dir_on_path(),
                |element| {
                    element.child(
                        div()
                            .px(px(12.))
                            .text_size(px(10.5))
                            .text_color(self.theme.fg2)
                            .child(SharedString::from(i18n::t!(
                                "settings.cli_not_on_path",
                                "dir" => cli_shim::shim_dir().display()
                            ))),
                    )
                },
            )
            .when_some(self.cli_shim_error.clone(), |element, error| {
                element.child(
                    div()
                        .px(px(12.))
                        .text_size(px(10.5))
                        .text_color(self.theme.err)
                        .child(error),
                )
            })
    }

    // ── Skills（エージェントの skill 置き場・agent_skills crate）────────────────────

    /// 一覧に含めるプロジェクト（アクティブなローカルのプロジェクトの根・リモートは `None`）。
    /// workspace が設定を開く直前に渡す。次の読み直しから効く。
    pub fn set_skills_project(&mut self, project: Option<PathBuf>) {
        self.skills_project = project;
    }

    /// Skills 節の中身を背景で読み直す（最新の世代だけを反映する）。
    fn refresh_skills(&mut self, cx: &mut Context<Self>) {
        self.skills_generation = self.skills_generation.wrapping_add(1);
        let generation = self.skills_generation;
        let project = self.skills_project.clone();
        cx.spawn(async move |view, cx| {
            let snapshot = cx
                .background_executor()
                .spawn(async move { load_skills(project.as_deref()) })
                .await;
            let applied = view.update(cx, |view, cx| {
                if view.skills_generation == generation {
                    view.skills = snapshot;
                    cx.notify();
                }
            });
            if applied.is_err() {
                // 設定画面ごと閉じた＝反映する先が無い。
            }
        })
        .detach();
    }

    /// necoder の skill を、無い置き場へ置き、necoder が書いた古い版を更新する。
    /// 人や別のツールが書いた `SKILL.md`（印が無い）はここからは上書きしない（CLI の `--force` だけ）。
    fn install_necoder_skill(&mut self, cx: &mut Context<Self>) {
        if self.skills_busy {
            return; // 連打防止
        }
        // skill の置き場（~/.claude など）は常用の necoder のエージェントも読む。Dev.app の実体を指す
        // skill を置くと、常用のエージェントが Dev 版を呼び、Dev.app を消せば壊れた skill が残る。
        if paths::is_dev_bundle() {
            self.skills_error = Some(i18n::t!("settings.dev_bundle_shared_install").into());
            cx.notify();
            return;
        }
        let Some(snapshot) = &self.skills else {
            return;
        };
        let targets: Vec<(PathBuf, bool)> = snapshot
            .placements
            .iter()
            .filter_map(|placement| match placement.state {
                Ok(agent_skills::StubState::Missing) => Some((placement.path.clone(), false)),
                Ok(agent_skills::StubState::Outdated) => Some((placement.path.clone(), true)),
                _ => None,
            })
            .collect();
        if targets.is_empty() {
            return;
        }
        self.skills_busy = true;
        self.skills_error = None;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let desired = agent_skills::stub_skill_md(&cli_shim::current_binary()?);
                    for (path, force) in targets {
                        agent_skills::install_stub(&path, &desired, force)?;
                    }
                    Ok::<_, anyhow::Error>(())
                })
                .await;
            let applied = view.update(cx, |view, cx| {
                view.skills_busy = false;
                if let Err(error) = result {
                    view.skills_error = Some(SharedString::from(format!("{error:#}")));
                }
                view.refresh_skills(cx);
                cx.notify();
            });
            if applied.is_err() {
                // 設定画面ごと閉じた＝結果を見せる先が無い（ファイルは書き終えている）。
            }
        })
        .detach();
    }

    /// 一覧の「どのエージェントが読むか」。製品名はそのまま、共通の置き場とプロジェクトは訳す。
    fn skill_scope_label(scope: agent_skills::SkillScope) -> String {
        match scope {
            agent_skills::SkillScope::ClaudeUser => {
                agent_skills::SkillAgent::ClaudeCode.label().to_string()
            }
            agent_skills::SkillScope::CodexUser => {
                agent_skills::SkillAgent::Codex.label().to_string()
            }
            agent_skills::SkillScope::SharedUser => i18n::t!("settings.skills_scope_shared"),
            agent_skills::SkillScope::ClaudeProject => {
                i18n::t!("settings.skills_scope_claude_project")
            }
            agent_skills::SkillScope::SharedProject => {
                i18n::t!("settings.skills_scope_shared_project")
            }
        }
    }

    /// 「Skills」セクション（AI エージェントのページの末尾）。上 = necoder の skill の設置 / 更新、
    /// 下 = 置き場で見つかった skill の一覧（名前・説明・場所・エージェント）。
    fn skills_section(&self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme.clone();
        let accent = self.accent;
        let heading = self.section_heading(
            i18n::t!("settings.skills_heading"),
            Some(i18n::t!("settings.skills_sub")),
        );
        let muted = |text: String| {
            div()
                .text_size(px(11.))
                .text_color(theme.fg2)
                .child(SharedString::from(text))
        };
        let Some(snapshot) = &self.skills else {
            return div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(heading)
                .child(self.pref_row(
                    i18n::t!("settings.skills_necoder_label"),
                    None,
                    muted(i18n::t!("settings.skills_checking")).into_any_element(),
                ));
        };
        let states: Vec<agent_skills::StubState> = snapshot
            .placements
            .iter()
            .filter_map(|placement| placement.state.clone().ok())
            .collect();
        let action = necoder_skill_action(&states);
        let action_button = |id: &'static str, text: String| {
            div()
                .id(id)
                .px(px(8.))
                .py(px(3.))
                .rounded(px(5.))
                .border_1()
                .border_color(theme.border)
                .text_size(px(11.))
                .text_color(theme.fg1)
                .cursor_pointer()
                .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                .child(SharedString::from(text))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|view, _, _window, cx| view.install_necoder_skill(cx)),
                )
        };
        // 状態に色相を使わない（UI-SPEC §1.3）: 「更新があります」は fg1 の文字、入っている印だけ
        // `ne` コマンドの行と同じ accent-dim のチップ。
        let control =
            if self.skills_busy {
                muted(i18n::t!("settings.skills_busy")).into_any_element()
            } else if action == NecoderSkillAction::Update {
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().text_size(px(11.)).text_color(theme.fg1).child(
                        SharedString::from(i18n::t!("settings.skills_update_available")),
                    ))
                    .child(action_button(
                        "skills-update",
                        i18n::t!("settings.skills_update_button"),
                    ))
                    .into_any_element()
            } else if action == NecoderSkillAction::Install {
                action_button("skills-install", i18n::t!("settings.skills_install_button"))
                    .into_any_element()
            } else if action == NecoderSkillAction::Installed {
                div()
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(5.))
                    .bg(accent.alpha(0.16))
                    .text_size(px(11.))
                    .text_color(accent)
                    .child(SharedString::from(i18n::t!(
                        "settings.skills_installed_chip"
                    )))
                    .into_any_element()
            } else {
                div().into_any_element()
            };
        let placements_sub = snapshot
            .placements
            .iter()
            .map(|placement| {
                format!(
                    "{} {}",
                    placement.agent.label(),
                    agent_skills::display_path(&placement.path, &snapshot.home)
                )
            })
            .collect::<Vec<_>>()
            .join(" · ");
        let mut notes = div().flex().flex_col().gap(px(2.)).px(px(12.));
        for placement in &snapshot.placements {
            let path = agent_skills::display_path(&placement.path, &snapshot.home);
            let note = match &placement.state {
                Ok(agent_skills::StubState::Foreign) => {
                    Some(i18n::t!("settings.skills_foreign", "path" => path))
                }
                Err(error) => Some(i18n::t!(
                    "settings.skills_read_error",
                    "path" => path,
                    "error" => error
                )),
                Ok(_) => None,
            };
            if let Some(note) = note {
                notes = notes.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme.fg2)
                        .child(SharedString::from(note)),
                );
            }
        }
        let mut list = div().flex().flex_col().gap(px(6.));
        if snapshot.skills.is_empty() {
            list = list.child(
                div()
                    .px(px(12.))
                    .py(px(9.))
                    .rounded(px(8.))
                    .bg(theme.bg2)
                    .border_1()
                    .border_color(theme.border)
                    .text_size(px(11.5))
                    .text_color(theme.fg2)
                    .child(SharedString::from(i18n::t!("settings.skills_empty"))),
            );
        }
        for skill in &snapshot.skills {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .bg(theme.bg2)
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(13.))
                                    .text_color(theme.fg0)
                                    .child(SharedString::from(skill.name.clone())),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(11.))
                                    .text_color(theme.fg2)
                                    .child(SharedString::from(Self::skill_scope_label(
                                        skill.scope,
                                    ))),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme.fg1)
                            .line_clamp(2)
                            .text_ellipsis()
                            .child(SharedString::from(skill.description.clone())),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(10.))
                            .text_color(theme.fg2)
                            .child(SharedString::from(agent_skills::display_path(
                                &skill.path,
                                &snapshot.home,
                            ))),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(heading)
            .child(self.pref_row(
                i18n::t!("settings.skills_necoder_label"),
                (!placements_sub.is_empty()).then_some(placements_sub),
                control,
            ))
            .child(notes)
            .when_some(self.skills_error.clone(), |element, error| {
                element.child(
                    div()
                        .px(px(12.))
                        .text_size(px(10.5))
                        .text_color(theme.err)
                        .child(error),
                )
            })
            .child(
                div()
                    .px(px(2.))
                    .pt(px(8.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.fg2)
                    .child(SharedString::from(i18n::t!(
                        "settings.skills_found",
                        "count" => snapshot.skills.len()
                    ))),
            )
            .child(list)
            .when(snapshot.skipped > 0, |element| {
                element.child(muted(i18n::t!(
                    "settings.skills_skipped",
                    "count" => snapshot.skipped
                )))
            })
    }

    // ── Preferences（設定の実効化・M13）──────────────────────────────────────────
    // settings.json を唯一の真実に、UI から各値を直接トグル/調整する。set_user_value が
    // 永続化 + observe_global 波及を担うので、変更は全ビューへ即反映される。

    fn set_pref_bool(&mut self, key: &'static str, value: bool, cx: &mut Context<Self>) {
        let result = set_user_value(cx, key, serde_json::Value::Bool(value));
        self.report_save(result, cx);
        cx.notify();
    }

    fn set_pref_int(&mut self, key: &'static str, value: i64, cx: &mut Context<Self>) {
        let result = set_user_value(cx, key, serde_json::json!(value));
        self.report_save(result, cx);
        cx.notify();
    }

    fn set_pref_float(&mut self, key: &'static str, value: f64, cx: &mut Context<Self>) {
        let result = set_user_value(cx, key, serde_json::json!(value));
        self.report_save(result, cx);
        cx.notify();
    }

    fn set_pref_string(&mut self, key: &'static str, value: &'static str, cx: &mut Context<Self>) {
        // 表示言語の「OS に合わせる」は値を消す（`locale` 無し = OS 追従・O27）。空文字も「未設定」
        // （`Option<String>` の設定を外す。例: Captain の解任）。null はキーごと外れる（`persist_user_values`）。
        let json = if (key == "locale" && value == LOCALE_FOLLOW_OS) || value.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::Value::String(value.to_string())
        };
        let result = set_user_value(cx, key, json);
        self.report_save(result, cx);
        cx.notify();
    }

    /// on/off スイッチ（つまみが左右にスライド・on=accent）。
    fn switch(&self, id: (&'static str, usize), on: bool) -> Stateful<Div> {
        let track = if on { self.accent } else { self.theme.bg3 };
        div()
            .id(id)
            .w(px(34.))
            .h(px(18.))
            .rounded(px(9.))
            .bg(track)
            .flex()
            .items_center()
            .px(px(2.))
            .cursor_pointer()
            .when(on, |element| element.justify_end())
            .child(div().size(px(14.)).rounded(px(7.)).bg(gpui::white()))
    }

    /// 設定行の器（左=ラベル+副題 / 右=コントロール）。
    ///
    /// 左列は `flex_1` + **`min_w_0` をセットで**付ける（crate 冒頭の GPUI の罠と同じ）。
    /// `min_w_0` が無いと、長い副題（MCP の stdio コマンドは絶対パスで 100 文字を超える）が
    /// 縮まずに右のコントロールを押し出し、**トグルが幅 0 に潰れて押せなくなる**
    /// （2026-09-10 の offscreen 目視で発見）。コントロール側も潰されないよう縮小を止める。
    fn pref_row(&self, label: String, sub: Option<String>, control: gpui::AnyElement) -> Div {
        self.pref_row_with_keywords(&[], label, sub, control)
    }

    /// 設定行の本体。検索中（O27）は当たらない行を**レイアウトから外す**（`display: none` は
    /// 列の gap も取らない）。`keywords` は検索でラベル・副題に加えて当てる語。
    fn pref_row_with_keywords(
        &self,
        keywords: &[&str],
        label: String,
        sub: Option<String>,
        control: gpui::AnyElement,
    ) -> Div {
        if !self.search_admits(keywords, &label, sub.as_deref()) {
            return div().hidden();
        }
        let theme = self.theme.clone();
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(12.))
            .py(px(9.))
            .rounded(px(8.))
            .bg(theme.bg2)
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(theme.fg0)
                            .child(SharedString::from(label)),
                    )
                    .when_some(sub, |element, sub| {
                        element.child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme.fg2)
                                .child(SharedString::from(sub)),
                        )
                    }),
            )
            .child(div().flex_shrink_0().child(control))
    }

    /// 設定行の器（上=ラベル+副題 / 下=コントロールが 1 行まるごと）。
    ///
    /// **横に伸びるコントロール（チップの列）は [`pref_row`] に入れない**。右列は
    /// `flex_shrink_0` なので、チップの合計幅が行を超えると左列だけが幅 0 まで潰れ、
    /// 日本語は空白が無いぶん 1 文字ずつ折り返って**ラベルが縦書きに見える**
    /// （テーマが 7 種に増えて発生・2026-09-13）。上下に分ければ、コントロールは
    /// 行いっぱいを使って `flex_wrap` で素直に折り返せる。
    fn pref_stack(&self, label: String, sub: Option<String>, control: gpui::AnyElement) -> Div {
        if !self.search_admits(&[], &label, sub.as_deref()) {
            return div().hidden();
        }
        let theme = self.theme.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(12.))
            .py(px(9.))
            .rounded(px(8.))
            .bg(theme.bg2)
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(theme.fg0)
                            .child(SharedString::from(label)),
                    )
                    .when_some(sub, |element, sub| {
                        element.child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme.fg2)
                                .child(SharedString::from(sub)),
                        )
                    }),
            )
            .child(div().w_full().min_w_0().child(control))
    }

    fn toggle_row(
        &self,
        key: &'static str,
        idx: usize,
        label: String,
        sub: Option<String>,
        value: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let control = self
            .switch((key, idx), value)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, _window, cx| view.set_pref_bool(key, !value, cx)),
            )
            .into_any_element();
        self.pref_row_with_keywords(&[key], label, sub, control)
    }

    fn stepper_button(
        &self,
        key: &'static str,
        id: (&'static str, usize),
        glyph: &'static str,
        target: f64,
        is_int: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = self.theme.clone();
        div()
            .id(id)
            .size(px(22.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.))
            .border_1()
            .border_color(theme.border)
            .text_size(px(13.))
            .text_color(theme.fg1)
            .cursor_pointer()
            .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
            .child(glyph)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, _window, cx| {
                    if is_int {
                        view.set_pref_int(key, target as i64, cx)
                    } else {
                        view.set_pref_float(key, target, cx)
                    }
                }),
            )
    }

    /// 数値ステッパー（[−] 値 [+]・min/max でクランプ）。int/float 兼用。
    fn stepper_row(
        &self,
        key: &'static str,
        label: String,
        value: f64,
        min: f64,
        max: f64,
        step: f64,
        is_int: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let (dec, inc) = stepper_targets(value, min, max, step);
        let display = if value.fract() == 0.0 {
            format!("{}", value as i64)
        } else {
            format!("{value:.1}")
        };
        let control = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(self.stepper_button(key, (key, 0), "−", dec, is_int, cx))
            .child(
                div()
                    .min_w(px(28.))
                    .text_size(px(12.5))
                    .text_color(self.theme.fg0)
                    .child(SharedString::from(display)),
            )
            .child(self.stepper_button(key, (key, 1), "+", inc, is_int, cx))
            .into_any_element();
        self.pref_row_with_keywords(&[key], label, None, control)
    }

    /// セグメント選択（複数値からひとつ・選択中は accent）。
    fn segmented_row(
        &self,
        key: &'static str,
        label: String,
        options: &[(&'static str, String)],
        current: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        self.segmented_row_with(key, label, None, options, current, false, cx)
    }

    /// セグメント行の本体。`preview` を立てると、押したときに保存に加えて
    /// [`SettingsViewEvent::PreviewSound`] を上げる（通知音は聴かないと選べない）。
    #[allow(clippy::too_many_arguments)]
    fn segmented_row_with(
        &self,
        key: &'static str,
        label: String,
        sub: Option<String>,
        options: &[(&'static str, String)],
        current: &str,
        preview: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = self.theme.clone();
        let accent = self.accent;
        // 通知音のように選択肢が増える行があるので折り返す（はみ出して押せなくなるのを防ぐ）。
        let mut segments = div()
            .flex()
            .flex_wrap()
            .justify_end()
            .items_center()
            .gap(px(4.));
        for (idx, (value, display)) in options.iter().enumerate() {
            let selected = *value == current;
            let value = *value;
            segments = segments.child(
                div()
                    .id((key, idx))
                    .px(px(9.))
                    .py(px(3.))
                    .rounded(px(5.))
                    .text_size(px(11.5))
                    .when(selected, |element| {
                        element.bg(accent.alpha(0.16)).text_color(accent)
                    })
                    .when(!selected, |element| {
                        element
                            .text_color(theme.fg2)
                            .cursor_pointer()
                            .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                    })
                    .child(SharedString::from(display.clone()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |view, _, _window, cx| {
                            view.set_pref_string(key, value, cx);
                            if preview {
                                cx.emit(SettingsViewEvent::PreviewSound {
                                    key,
                                    value: value.to_string(),
                                });
                            }
                        }),
                    ),
            );
        }
        // 選択肢の名前でも当てる（「Glass」で通知音の行に着く等）。
        let keywords: Vec<&str> = std::iter::once(key)
            .chain(options.iter().map(|(_, display)| display.as_str()))
            .collect();
        self.pref_row_with_keywords(&keywords, label, sub, segments.into_any_element())
    }

    /// 数の選択（`terminal_scrollback` のように値が数の設定・選択中は accent）。見た目はセグメント行と同じ。
    /// セグメント行は値を文字列で書くので、数の設定はこちらを使う（文字列だと型が合わず読めなくなる）。
    fn number_choice_row(
        &self,
        key: &'static str,
        label: String,
        sub: Option<String>,
        options: &[(i64, String)],
        current: i64,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = self.theme.clone();
        let accent = self.accent;
        let mut segments = div()
            .flex()
            .flex_wrap()
            .justify_end()
            .items_center()
            .gap(px(4.));
        for (idx, (value, display)) in options.iter().enumerate() {
            let selected = *value == current;
            let value = *value;
            segments = segments.child(
                div()
                    .id((key, idx))
                    .px(px(9.))
                    .py(px(3.))
                    .rounded(px(5.))
                    .text_size(px(11.5))
                    .when(selected, |element| {
                        element.bg(accent.alpha(0.16)).text_color(accent)
                    })
                    .when(!selected, |element| {
                        element
                            .text_color(theme.fg2)
                            .cursor_pointer()
                            .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                    })
                    .child(SharedString::from(display.clone()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |view, _, _window, cx| view.set_pref_int(key, value, cx)),
                    ),
            );
        }
        let keywords: Vec<&str> = std::iter::once(key)
            .chain(options.iter().map(|(_, display)| display.as_str()))
            .collect();
        self.pref_row_with_keywords(&keywords, label, sub, segments.into_any_element())
    }

    /// 「外観」セクション。テーマをチップの列で並べ、クリックで即適用 + settings.json へ保存する。
    /// 適用（全ビューへの波及）は shell の apply_theme が要るので [`SettingsViewEvent::SelectTheme`] で上げる。
    fn appearance_section(&self, settings: &Settings, cx: &mut Context<Self>) -> Div {
        let theme = self.theme.clone();
        let (user_font_size, agent_font_size) = settings.agent_font_sizes();
        let accent = self.accent;
        let current = settings.theme.as_str();
        let mut chips = div().flex().flex_wrap().gap(px(4.));
        for (index, (display, source)) in self.themes.iter().enumerate() {
            // settings.json には組み込みなら id（necoder-dark 等）、同梱/ユーザーなら表示名が入る。
            // resolve はどちらでも引けるので、選択中判定も両方に一致させる。
            let selected = current == display.as_ref()
                || matches!(source, theme_core::ThemeSource::BuiltIn(id) if current == *id);
            let source = source.clone();
            chips = chips.child(
                div()
                    .id(("theme-chip", index))
                    .px(px(9.))
                    .py(px(3.))
                    .rounded(px(5.))
                    .text_size(px(11.5))
                    .when(selected, |element| {
                        element.bg(accent.alpha(0.16)).text_color(accent)
                    })
                    .when(!selected, |element| {
                        element
                            .text_color(theme.fg2)
                            .cursor_pointer()
                            .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                    })
                    .child(display.clone())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |_, _, _window, cx| {
                            cx.emit(SettingsViewEvent::SelectTheme(source.clone()))
                        }),
                    ),
            );
        }
        let open_json = div()
            .id("open-settings-json")
            .px(px(8.))
            .py(px(3.))
            .rounded(px(5.))
            .border_1()
            .border_color(theme.border)
            .text_size(px(11.))
            .text_color(theme.fg1)
            .cursor_pointer()
            .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
            .child(SharedString::from(i18n::t!("settings.open_json_button")))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _window, cx| cx.emit(SettingsViewEvent::OpenSettingsJson)),
            )
            .into_any_element();
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg1)
                            .child(SharedString::from(i18n::t!("settings.appearance_heading"))),
                    )
                    // 検索中は結果の面がページ名を出すので、ページの見出しは外す（O27）。
                    .when(self.searching(), |heading| heading.hidden()),
            )
            // チップは数がテーマの数だけ増える＝右列に収まらない。上下 2 段の器を使う。
            // チップの下に、選択中のテーマの色を 1 つずつ変える「色を個別に変える」を置く（検索中は出さない）。
            .child(
                self.pref_stack(
                    i18n::t!("settings.theme_label"),
                    None,
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(chips)
                        .when(!self.searching(), |element| {
                            element.child(self.theme_details(settings, cx))
                        })
                        .into_any_element(),
                ),
            )
            // 表示言語（O27）。言語名はどの言語でも自分の言語で書く（日本語 / English）。
            .child(self.segmented_row_with(
                "locale",
                i18n::t!("settings.locale_label"),
                None,
                &[
                    (LOCALE_FOLLOW_OS, i18n::t!("settings.locale_follow_os")),
                    ("ja", i18n::t!("settings.locale_ja")),
                    ("en", i18n::t!("settings.locale_en")),
                ],
                settings.locale.as_deref().unwrap_or(LOCALE_FOLLOW_OS),
                false,
                cx,
            ))
            // 書体（O27）: 入っている書体から選ぶ。空 = 同梱の既定（ターミナルはコードの書体に揃える）。
            .child(self.font_row(
                "ui_font_family",
                i18n::t!("settings.font_ui"),
                &settings.ui_font_family,
                i18n::t!("settings.font_default"),
                cx,
            ))
            .child(self.font_row(
                "code_font_family",
                i18n::t!("settings.font_code"),
                &settings.code_font_family,
                i18n::t!("settings.font_default"),
                cx,
            ))
            .child(self.font_row(
                "terminal_font_family",
                i18n::t!("settings.font_terminal"),
                &settings.terminal_font_family,
                i18n::t!("settings.font_terminal_default"),
                cx,
            ))
            .child(self.stepper_row(
                "agent_user_font_size",
                i18n::t!("settings.pref_agent_user_font_size"),
                f64::from(user_font_size),
                8.0,
                32.0,
                1.0,
                false,
                cx,
            ))
            .child(self.stepper_row(
                "agent_font_size",
                i18n::t!("settings.pref_agent_font_size"),
                f64::from(agent_font_size),
                8.0,
                32.0,
                1.0,
                false,
                cx,
            ))
            // 行の詰め具合（O27）: エクスプローラ・ピッカー・検索の結果・Fleet の Task の行の高さ。
            .child(self.segmented_row_with(
                "density",
                i18n::t!("settings.density_label"),
                None,
                &[
                    ("compact", i18n::t!("settings.density_compact")),
                    ("cozy", i18n::t!("settings.density_cozy")),
                ],
                match settings.density {
                    Density::Compact => "compact",
                    Density::Cozy => "cozy",
                },
                false,
                cx,
            ))
            .child(self.pref_row(i18n::t!("settings.open_json"), None, open_json))
    }

    /// 書体の 1 行（O27）: 副題に今の書体（空なら既定の言い方）、右に「選ぶ…」（shell のピッカー）と
    /// 「既定に戻す」（設定がある時だけ）。
    fn font_row(
        &self,
        key: &'static str,
        label: String,
        current: &str,
        default_sub: String,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = self.theme.clone();
        let small_button = |id: String, label: String| {
            div()
                .id(SharedString::from(id))
                .px(px(8.))
                .py(px(3.))
                .rounded(px(5.))
                .border_1()
                .border_color(theme.border)
                .text_size(px(11.))
                .text_color(theme.fg1)
                .cursor_pointer()
                .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                .child(SharedString::from(label))
        };
        let current = current.trim().to_string();
        let control = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                small_button(format!("font-pick-{key}"), i18n::t!("settings.font_pick"))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |_, _, _window, cx| {
                            cx.emit(SettingsViewEvent::PickFont { key })
                        }),
                    ),
            )
            .when(!current.is_empty(), |row| {
                row.child(
                    small_button(format!("font-reset-{key}"), i18n::t!("settings.font_reset"))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |view, _, _window, cx| {
                                let result = set_user_value(
                                    cx,
                                    key,
                                    serde_json::Value::String(String::new()),
                                );
                                view.report_save(result, cx);
                                cx.notify();
                            }),
                        ),
                )
            })
            .into_any_element();
        let sub = if current.is_empty() {
            default_sub
        } else {
            current
        };
        self.pref_row_with_keywords(&[key, "font"], label, Some(sub), control)
    }

    // ── AI エージェント（ページ「AI エージェント」・一覧は agents_page）──────────────────────

    /// 権限モードの既定（O16）: 「エージェントの既定」/「聞かずに進める（Yolo）」の 2 択と、ピルで選んで
    /// 覚えているモードの一覧（押すと忘れる）。選ぶと覚えているモードを全部消して一括で揃える。
    fn permission_default_rows(&self, settings: &Settings, cx: &mut Context<Self>) -> Div {
        let theme = self.theme.clone();
        let bypass = settings.agent_permission_default == "bypass";
        let chip = |id: &'static str, label: String, chosen: bool| {
            div()
                .id(id)
                .flex_none()
                .whitespace_nowrap()
                .px(px(8.))
                .h(px(22.))
                .flex()
                .items_center()
                .rounded(px(5.))
                .text_size(px(11.))
                .cursor_pointer()
                .when(chosen, |chip| chip.bg(theme.bg3).text_color(theme.fg0))
                .when(!chosen, |chip| {
                    chip.border_1()
                        .border_color(theme.border)
                        .text_color(theme.fg1)
                        .hover(|style| style.text_color(theme.fg0))
                })
                .child(SharedString::from(label))
        };
        let choices = div()
            .flex()
            .gap(px(4.))
            .child(
                chip(
                    "permission-default-agent",
                    i18n::t!("settings.permission_default_agent"),
                    !bypass,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|view, _, _window, cx| {
                        view.choose_permission_default("default", cx)
                    }),
                ),
            )
            .child(
                chip(
                    "permission-default-bypass",
                    i18n::t!("settings.permission_default_bypass"),
                    bypass,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|view, _, _window, cx| {
                        view.choose_permission_default("bypass", cx)
                    }),
                ),
            );
        let mut rows = div().flex().flex_col().gap(px(6.)).child(self.pref_row(
            i18n::t!("settings.permission_default"),
            Some(i18n::t!("settings.permission_default_sub")),
            choices.into_any_element(),
        ));
        // 足したエージェント（H1・H2）の記憶も同じく並べる（id で覚えている）。
        let remembered: Vec<(usize, SharedString, String, String)> = agent_catalog(cx)
            .agents()
            .iter()
            .enumerate()
            .filter_map(|(index, agent)| {
                let mode = settings
                    .agent_config_defaults
                    .get(agent.id())?
                    .get("mode")
                    .filter(|mode| !mode.is_empty())?;
                Some((
                    index,
                    SharedString::from(agent.id().to_string()),
                    agent.label().to_string(),
                    mode.clone(),
                ))
            })
            .collect();
        if !remembered.is_empty() {
            let mut line =
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.))
                    .pl(px(12.))
                    .child(div().text_size(px(10.5)).text_color(theme.fg2).child(
                        SharedString::from(i18n::t!("settings.permission_remembered")),
                    ));
            for (index, agent_id, label, mode) in remembered {
                line = line.child(
                    div()
                        .id(("permission-forget", index))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .px(px(8.))
                        .h(px(20.))
                        .rounded(px(5.))
                        .border_1()
                        .border_color(theme.border)
                        .text_size(px(11.))
                        .text_color(theme.fg1)
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                        .child(SharedString::from(format!("{label} · {mode}")))
                        .child(div().text_color(theme.fg2).child("✕"))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |view, _, _window, cx| {
                                view.forget_remembered_mode(&agent_id, cx)
                            }),
                        ),
                );
            }
            rows = rows.child(line);
        }
        rows
    }

    fn choose_permission_default(&mut self, value: &str, cx: &mut Context<Self>) {
        let result = set_permission_default(cx, value);
        self.report_save(result, cx);
        cx.notify();
    }

    fn forget_remembered_mode(&mut self, agent_id: &str, cx: &mut Context<Self>) {
        let result = forget_agent_config_default(cx, agent_id, "mode");
        self.report_save(result, cx);
        cx.notify();
    }

    // ── ページの器（左ナビ + ページ面）──────────────────────────────────────────

    /// ナビの行を押した。**ページの選択は永続化しない**（[`SettingsPage`]）。
    /// 開発用（offscreen 検証）: ページを指定して開く。`"prefs"` / `"mcp"` / `"agents"` …
    #[cfg(debug_assertions)]
    pub fn debug_select_page(&mut self, page: &str, cx: &mut Context<Self>) {
        let page = match page {
            "prefs" => SettingsPage::Preferences,
            "connections" => SettingsPage::Connections,
            "mcp" => SettingsPage::Mcp,
            "appearance" => SettingsPage::Appearance,
            "remote" => SettingsPage::Remote,
            _ => SettingsPage::Agents,
        };
        self.select_page(page, cx);
    }

    /// スマホ連携のページを開き、登録済みの端末をすぐ読み直す（新しい端末の知らせから来る）。
    pub fn open_remote_devices(&mut self, cx: &mut Context<Self>) {
        if self.searching() {
            self.clear_search(cx);
        }
        self.remote_devices.mark_stale();
        self.select_page(SettingsPage::Remote, cx);
        cx.notify();
    }

    fn select_page(&mut self, page: SettingsPage, cx: &mut Context<Self>) {
        if self.page != page {
            self.page = page;
            cx.notify();
        }
    }

    /// セクション見出し（太字ラベル + 副題）。ナビのラベルと同じキーを引く側の相方。
    fn section_heading(&self, title: String, sub: Option<String>) -> Div {
        let theme = self.theme.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg1)
                    .child(SharedString::from(title)),
            )
            .when_some(sub, |element, sub| {
                element.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.fg2)
                        .child(SharedString::from(sub)),
                )
            })
    }

    /// 左ナビ（ページの目次）。**スクロールしない** — どこに居るかが常に見える（UI-SPEC §12）。
    fn nav_column(&self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme.clone();
        let accent = self.accent;
        let enabled = self
            .mcp_servers
            .iter()
            .filter(|server| server.enabled)
            .count();
        let mut column = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .flex_none()
            .w(px(184.))
            .h_full()
            .px(px(12.))
            .py(px(24.))
            .border_r_1()
            .border_color(theme.border)
            .child(
                div()
                    .px(px(8.))
                    .pb(px(10.))
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg0)
                    .child(SharedString::from(i18n::t!("settings.title"))),
            )
            .child(self.search_box(cx));
        let searching = self.searching();
        for (index, page) in SettingsPage::ALL.iter().enumerate() {
            let page = *page;
            let selected = !searching && self.page == page;
            // MCP だけは「有効/全体」を添える＝開かなくても状態が見える。
            let badge = (page == SettingsPage::Mcp)
                .then(|| {
                    let (connected, connectors_on) = self.connector_counts(&get(cx));
                    let total = self.mcp_servers.len() + connected;
                    (total > 0).then(|| format!("{}/{total}", enabled + connectors_on))
                })
                .flatten();
            column = column.child(
                div()
                    .id(("settings-nav", index))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(30.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .text_size(px(12.5))
                    // 非選択でも 2px を敷いて（透明）、選択で文字位置がずれないようにする。
                    .border_l_2()
                    .border_color(if selected {
                        accent
                    } else {
                        gpui::transparent_black()
                    })
                    .when(selected, |element| {
                        element.bg(theme.bg3).text_color(theme.fg0)
                    })
                    .when(!selected, |element| {
                        element
                            .text_color(theme.fg1)
                            .cursor_pointer()
                            .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(SharedString::from(i18n::t!(page.heading_key()))),
                    )
                    .when_some(badge, |element, badge| {
                        element.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.))
                                .text_color(theme.fg2)
                                .child(SharedString::from(badge)),
                        )
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |view, _, _window, cx| view.open_page(page, cx)),
                    ),
            );
        }
        column
    }

    /// ナビの頭の検索欄（O27）。打つと右が全ページの一致した設定になる。✕ で消す。
    fn search_box(&self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme.clone();
        let blank = self.search_query.is_empty();
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .mb(px(8.))
            .h(px(28.))
            .px(px(8.))
            .rounded(px(6.))
            .bg(theme.bg2)
            .border_1()
            .border_color(theme.border)
            .text_size(px(12.))
            .child(div().flex_none().text_color(theme.fg2).child("⌕"))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    // 高さを与えないと 1 行ぶんに潰れて文字が出ない（transcript の検索欄と同じ）。
                    .h(px(18.))
                    .child(self.search.clone())
                    .when(blank, |field| {
                        field.child(
                            div()
                                .absolute()
                                .top(px(0.))
                                .left(px(1.))
                                .text_color(theme.fg2)
                                .child(SharedString::from(i18n::t!("settings.search_placeholder"))),
                        )
                    }),
            )
            .when(!blank, |row| {
                row.child(
                    div()
                        .id("settings-search-clear")
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(theme.fg2)
                        .cursor_pointer()
                        .hover(|style| style.text_color(theme.fg0))
                        .child("✕")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|view, _, _window, cx| view.clear_search(cx)),
                        ),
                )
            })
    }

    /// 選ばれているページの中身。1 ページ = 1 セクション（エージェントだけ `ne` コマンドと Skills を伴う）。
    fn page_body(&self, page: SettingsPage, settings: &Settings, cx: &mut Context<Self>) -> Div {
        match page {
            SettingsPage::Agents => div()
                .flex()
                .flex_col()
                .gap(px(14.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(self.section_heading(i18n::t!("settings.agents_heading"), None))
                        // ホスト（このマシン / SSH 先）を切り替えて、その機械での状態を見る（#38 H2）。
                        .child(self.agent_host_row(cx))
                        .child(self.agents_list(settings, true, cx))
                        // レジストリの全件から足す（H2）。初回の案内には出さない。
                        .child(self.add_agent_row(cx))
                        .child(self.permission_default_rows(settings, cx)),
                )
                // 導入系（エージェント CLI）の直後に `ne` コマンドを並べる。
                // Windows は W フェーズまで非対応＝セクションごと出さない。
                .when(cli_shim::supported(), |element| {
                    element.child(self.cli_section(cx))
                })
                // エージェントが読む手順書（SKILL.md）。`ne` の次＝「エージェントに necoder を教える」の並び。
                .child(self.skills_section(cx)),
            SettingsPage::Connections => self.connections_section(settings, cx),
            SettingsPage::Mcp => self.mcp_section(cx),
            SettingsPage::Appearance => self.appearance_section(settings, cx),
            SettingsPage::Remote => self.remote_section(cx),
            SettingsPage::Preferences => self.preferences_section(settings, cx),
        }
    }

    /// 検索結果の組（O27）: ナビの順に、当たったページとその中身（行で当てるページ）と当たった数。
    /// 行で当てるページは実物の行をそのまま出す（その場で切り替えられる）。当たらなかった行は
    /// レイアウトから外れている。ほかのページはページ名と副題で当て、中身は出さない。
    fn search_sections(
        &self,
        settings: &Settings,
        cx: &mut Context<Self>,
    ) -> Vec<(SettingsPage, Option<Div>, usize)> {
        let mut sections = Vec::new();
        for page in SettingsPage::ALL {
            if page.searches_rows() {
                self.search_hits.set(0);
                let body = self.page_body(page, settings, cx);
                let hits = self.search_hits.get();
                if hits > 0 {
                    sections.push((page, Some(body), hits));
                }
            } else {
                let heading = i18n::t!(page.heading_key());
                let sub = page.sub_key().map(|key| i18n::t!(key)).unwrap_or_default();
                if search_matches(&self.search_query, &[&heading, &sub]) {
                    sections.push((page, None, 1));
                }
            }
        }
        sections
    }

    /// 検索中の右の面: 件数 → ページごとに「ページ名 ›」（押すとそのページを開く）+ 当たった行。
    fn search_results(&self, settings: &Settings, cx: &mut Context<Self>) -> Div {
        let theme = self.theme.clone();
        let sections = self.search_sections(settings, cx);
        let total: usize = sections.iter().map(|(_, _, hits)| hits).sum();
        let mut results = div().flex().flex_col().gap(px(18.)).child(
            div()
                .text_size(px(11.5))
                .text_color(theme.fg2)
                .child(SharedString::from(if total == 0 {
                    i18n::t!("settings.search_none")
                } else {
                    i18n::t!("settings.search_count", "count" => total)
                })),
        );
        for (index, (page, body, _)) in sections.into_iter().enumerate() {
            let link = div()
                .id(("settings-search-page", index))
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg1)
                .cursor_pointer()
                .hover(|style| style.text_color(theme.fg0))
                .child(SharedString::from(i18n::t!(page.heading_key())))
                .child(div().text_color(theme.fg2).child("›"))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, _, _window, cx| view.open_page(page, cx)),
                );
            results = results.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(link)
                    .children(body),
            );
        }
        results
    }

    // ── MCP サーバ（ACP セッションへ渡す道具）────────────────────────────────────

    /// 1 件の on/off を保存し、一覧を読み直す（次に開くスレッドのセッションから効く）。
    fn toggle_mcp_server(&mut self, name: String, enabled: bool, cx: &mut Context<Self>) {
        let result = set_mcp_enabled(cx, &name, enabled);
        self.report_save(result, cx);
        self.mcp_servers = mcp_servers(cx);
        cx.notify();
    }

    /// 「MCP サーバ」セクション。necoder の設定に書いたものと、他ツール（Codex CLI /
    /// Claude Code / Cursor）の設定から**発見**したものを 1 つの一覧に並べ、トグルで有効化する。
    ///
    /// ACP は「どの MCP サーバへ繋ぐか」をクライアントが決めるプロトコルなので、ここで on に
    /// したものだけがエージェントから見える（エージェント側の設定ファイルはセッションに出てこない）。
    /// 発見しただけのものが既定 off なのは、他人の設定を根拠に子プロセスを起こしたり課金される
    /// リモートサーバへ繋いだりしないため。
    fn mcp_section(&self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme.clone();
        let total = self.mcp_servers.len();
        let enabled_count = self
            .mcp_servers
            .iter()
            .filter(|server| server.enabled)
            .count();
        // claude.ai アカウントのコネクタは necoder の一覧を通らずに Claude のスレッドへ入ってくる
        // （ここで選んだ物だけを渡す、の唯一の例外）。だからこのページの一番上で切れるようにする。
        let settings = get(cx).clone();
        let connectors = settings.claude_ai_connectors;
        let chat_connectors = settings.chat.connectors;
        let connector_services = self.connectors_section(&settings, cx);
        let mut rows = div().flex().flex_col().gap(px(6.));
        let mut shown = 0usize;
        for (index, server) in self.mcp_servers.iter().enumerate() {
            if !self.mcp_row_visible(server) {
                continue;
            }
            shown += 1;
            let name = server.name.clone();
            let enabled = server.enabled;
            let source = mcp_source_label(server.source);
            let control = self
                .switch(("mcp-server", index), enabled)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, _, _window, cx| {
                        view.toggle_mcp_server(name.clone(), !enabled, cx)
                    }),
                )
                .into_any_element();
            rows = rows.child(self.pref_row(
                server.name.clone(),
                Some(format!("{source} · {}", server.transport.summary())),
                control,
            ));
        }
        // 1 件も無い（＝登録のしかたを案内する）と、絞り込んだ結果 0 件は別の話なので文言を分ける。
        if total == 0 || shown == 0 {
            let message = if total == 0 {
                i18n::t!("settings.mcp_empty")
            } else {
                i18n::t!("settings.mcp_filtered_empty")
            };
            rows = rows.child(
                div()
                    .px(px(12.))
                    .py(px(9.))
                    .rounded(px(8.))
                    .bg(theme.bg2)
                    .border_1()
                    .border_color(theme.border)
                    .text_size(px(11.5))
                    .text_color(theme.fg2)
                    .child(SharedString::from(message)),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(self.section_heading(
                i18n::t!("settings.connectors_heading"),
                Some(i18n::t!("settings.connectors_sub")),
            ))
            // claude.ai のコネクタは**サーバの一覧ではない**（necoder の設定を通らずに入ってくる物を
            // 切る口）ので、下の件数・絞り込み・一覧の外に置く。
            .child(
                self.pref_row_with_keywords(
                    &["chat.connectors", "gmail"],
                    i18n::t!("settings.connectors_chat"),
                    Some(i18n::t!("settings.connectors_chat_sub")),
                    self.switch(("chat-connectors", 0), chat_connectors)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |view, _, _window, cx| {
                                let result = set_nested_user_value(
                                    cx,
                                    "chat",
                                    "connectors",
                                    serde_json::Value::Bool(!chat_connectors),
                                );
                                view.report_save(result, cx);
                                cx.notify();
                            }),
                        )
                        .into_any_element(),
                ),
            )
            .child(self.toggle_row(
                "claude_ai_connectors",
                0,
                i18n::t!("settings.connectors_editor"),
                Some(i18n::t!("settings.connectors_editor_sub")),
                connectors,
                cx,
            ))
            .child(connector_services)
            .child(
                div()
                    .mt(px(6.))
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg1)
                    .child(SharedString::from(i18n::t!("settings.mcp_heading"))),
            )
            // 件数と絞り込みは 1 件でもある時だけ（空の画面に操作子を並べても読ませるだけ）。
            .when(total > 0, |element| {
                element.child(self.mcp_filter_bar(total, enabled_count, cx))
            })
            .child(rows)
            .child(
                // 注記は fg2（色は識別のためだけに使う・UI-SPEC §1。ここを accent にしない）。
                div()
                    .px(px(12.))
                    .text_size(px(10.5))
                    .text_color(theme.fg2)
                    .child(SharedString::from(i18n::t!("settings.mcp_note"))),
            )
    }

    /// 絞り込み（出所 / 有効のみ）を通る行か。
    fn mcp_row_visible(&self, server: &acp_client::mcp::McpServerConfig) -> bool {
        self.mcp_filter_source
            .is_none_or(|source| source == server.source)
            && (!self.mcp_filter_enabled_only || server.enabled)
    }

    fn set_mcp_filter_source(
        &mut self,
        source: Option<acp_client::mcp::McpSource>,
        cx: &mut Context<Self>,
    ) {
        self.mcp_filter_source = source;
        cx.notify();
    }

    fn toggle_mcp_filter_enabled_only(&mut self, cx: &mut Context<Self>) {
        self.mcp_filter_enabled_only = !self.mcp_filter_enabled_only;
        cx.notify();
    }

    /// 「N 件中 M 件有効」+ 絞り込みチップ。**実際に 1 件以上ある出所だけ**をチップにする
    /// （押しても何も起きないチップを並べない）。
    fn mcp_filter_bar(&self, total: usize, enabled_count: usize, cx: &mut Context<Self>) -> Div {
        let theme = self.theme.clone();
        let mut chips = div().flex().flex_wrap().items_center().gap(px(4.)).child(
            self.filter_chip(
                ("mcp-filter", 0),
                i18n::t!("settings.mcp_filter_all"),
                self.mcp_filter_source.is_none(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, _, _window, cx| view.set_mcp_filter_source(None, cx)),
            ),
        );
        for (index, source) in MCP_SOURCES.iter().enumerate() {
            let source = *source;
            if !self
                .mcp_servers
                .iter()
                .any(|server| server.source == source)
            {
                continue;
            }
            chips = chips.child(
                self.filter_chip(
                    ("mcp-filter", index + 1),
                    mcp_source_label(source),
                    self.mcp_filter_source == Some(source),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, _, _window, cx| {
                        view.set_mcp_filter_source(Some(source), cx)
                    }),
                ),
            );
        }
        chips = chips.child(
            self.filter_chip(
                ("mcp-filter", MCP_SOURCES.len() + 1),
                i18n::t!("settings.mcp_filter_enabled"),
                self.mcp_filter_enabled_only,
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, _, _window, cx| view.toggle_mcp_filter_enabled_only(cx)),
            ),
        );
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .px(px(12.))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.fg2)
                    .child(SharedString::from(i18n::t!(
                        "settings.mcp_count",
                        "total" => total,
                        "enabled" => enabled_count,
                    ))),
            )
            .child(chips)
    }

    /// 絞り込みチップ（選択 = accent-dim。外観のテーマチップと同じ書式）。
    fn filter_chip(
        &self,
        id: (&'static str, usize),
        label: String,
        selected: bool,
    ) -> Stateful<Div> {
        let theme = self.theme.clone();
        let accent = self.accent;
        div()
            .id(id)
            .px(px(9.))
            .py(px(3.))
            .rounded(px(5.))
            .text_size(px(11.5))
            .cursor_pointer()
            .when(selected, |element| {
                element.bg(accent.alpha(0.16)).text_color(accent)
            })
            .when(!selected, |element| {
                element
                    .text_color(theme.fg2)
                    .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
            })
            .child(SharedString::from(label))
    }

    /// 「動作とエディタ」セクション（真実は settings.json・ここは操作面）。
    fn preferences_section(&self, settings: &Settings, cx: &mut Context<Self>) -> Div {
        let theme = self.theme.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg1)
                            .child(SharedString::from(i18n::t!("settings.prefs_heading"))),
                    )
                    .when(self.searching(), |heading| heading.hidden()),
            )
            .child(self.toggle_row(
                "submit_on_enter",
                0,
                i18n::t!("settings.pref_submit_on_enter"),
                Some(i18n::t!("settings.pref_submit_on_enter_sub")),
                settings.submit_on_enter,
                cx,
            ))
            .child(self.toggle_row(
                "soft_wrap",
                1,
                i18n::t!("settings.pref_soft_wrap"),
                Some(i18n::t!("settings.pref_soft_wrap_sub")),
                settings.soft_wrap,
                cx,
            ))
            .child(self.toggle_row(
                "format_on_save",
                2,
                i18n::t!("settings.pref_format_on_save"),
                None,
                settings.format_on_save,
                cx,
            ))
            // プレビュータブ（O26）。値は settings.json の `preview_tabs`。
            .child(self.toggle_row(
                "preview_tabs",
                8,
                i18n::t!("settings.pref_preview_tabs"),
                Some(i18n::t!("settings.pref_preview_tabs_sub")),
                settings.preview_tabs,
                cx,
            ))
            // 自動保存（O26）。値は settings.json の `auto_save`。
            .child(self.segmented_row_with(
                "auto_save",
                i18n::t!("settings.pref_auto_save"),
                None,
                &[
                    ("off", i18n::t!("settings.auto_save_off")),
                    ("focus_change", i18n::t!("settings.auto_save_focus_change")),
                    ("after_delay", i18n::t!("settings.auto_save_after_delay")),
                ],
                &settings.auto_save,
                false,
                cx,
            ))
            .child(self.toggle_row(
                "agent_auto_name",
                3,
                i18n::t!("settings.pref_agent_auto_name"),
                None,
                settings.agent_auto_name,
                cx,
            ))
            .child(self.toggle_row(
                "agent_prewarm",
                6,
                i18n::t!("settings.pref_agent_prewarm"),
                Some(i18n::t!("settings.pref_agent_prewarm_sub")),
                settings.agent_prewarm,
                cx,
            ))
            .child(self.toggle_row(
                "agent_pinned_prompt",
                4,
                i18n::t!("settings.pref_agent_pinned_prompt"),
                Some(i18n::t!("settings.pref_agent_pinned_prompt_sub")),
                settings.agent_pinned_prompt,
                cx,
            ))
            .child(self.toggle_row(
                "update_check",
                7,
                i18n::t!("settings.pref_update_check"),
                Some(i18n::t!("settings.pref_update_check_sub")),
                settings.update_check,
                cx,
            ))
            .child(self.toggle_row(
                "reduce_motion",
                5,
                i18n::t!("settings.pref_reduce_motion"),
                None,
                settings.reduce_motion,
                cx,
            ))
            .child(self.stepper_row(
                "font_size",
                i18n::t!("settings.pref_font_size"),
                settings.font_size as f64,
                8.0,
                32.0,
                1.0,
                false,
                cx,
            ))
            .child(self.stepper_row(
                "tab_size",
                i18n::t!("settings.pref_tab_size"),
                settings.tab_size as f64,
                1.0,
                16.0,
                1.0,
                true,
                cx,
            ))
            // ターミナルの見た目（O25）。値は settings.json の `terminal_*`（フォントは JSON だけ）。
            .child(self.stepper_row(
                "terminal_font_size",
                i18n::t!("settings.pref_terminal_font_size"),
                f64::from(settings.terminal_font_size),
                // 範囲は terminal_view の丸め（8〜32）と同じ。エディタの文字の大きさとも揃える。
                8.0,
                32.0,
                1.0,
                false,
                cx,
            ))
            .child(self.number_choice_row(
                "terminal_scrollback",
                i18n::t!("settings.pref_terminal_scrollback"),
                None,
                &[
                    (
                        1_000,
                        i18n::t!("settings.terminal_scrollback_lines", "n" => "1,000"),
                    ),
                    (
                        10_000,
                        i18n::t!("settings.terminal_scrollback_lines", "n" => "10,000"),
                    ),
                    (
                        50_000,
                        i18n::t!("settings.terminal_scrollback_lines", "n" => "50,000"),
                    ),
                    (
                        100_000,
                        i18n::t!("settings.terminal_scrollback_lines", "n" => "100,000"),
                    ),
                ],
                i64::try_from(settings.terminal_scrollback).unwrap_or(i64::MAX),
                cx,
            ))
            .child(self.segmented_row_with(
                "terminal_cursor",
                i18n::t!("settings.pref_terminal_cursor"),
                None,
                &[
                    ("block", i18n::t!("settings.terminal_cursor_block")),
                    ("bar", i18n::t!("settings.terminal_cursor_bar")),
                    ("underline", i18n::t!("settings.terminal_cursor_underline")),
                ],
                &settings.terminal_cursor,
                false,
                cx,
            ))
            .child(self.segmented_row(
                "terminal_position",
                i18n::t!("settings.pref_terminal_position"),
                &[
                    ("bottom", i18n::t!("settings.terminal_position_bottom")),
                    ("right", i18n::t!("settings.terminal_position_right")),
                ],
                &settings.terminal_position,
                cx,
            ))
            .child(self.terminal_color_scheme_row(settings, cx))
            .child(self.terminal_shell_row(settings, cx))
            .child(self.ghostty_import_row(cx))
            .child(self.segmented_row_with(
                "sound_done",
                i18n::t!("settings.pref_sound_done"),
                None,
                &sound_options(),
                &settings.sound_done,
                true,
                cx,
            ))
            .child(self.segmented_row_with(
                "sound_waiting",
                i18n::t!("settings.pref_sound_waiting"),
                None,
                &sound_options(),
                &settings.sound_waiting,
                true,
                cx,
            ))
            // 通知音の大きさ（O13）。0 は鳴らさない。
            .child(self.stepper_row(
                "sound_volume",
                i18n::t!("settings.pref_sound_volume"),
                settings.sound_volume as f64,
                0.0,
                100.0,
                10.0,
                true,
                cx,
            ))
            .child(self.toggle_row(
                "system_notifications",
                7,
                i18n::t!("settings.pref_system_notifications"),
                Some(i18n::t!("settings.pref_system_notifications_sub")),
                settings.system_notifications,
                cx,
            ))
            // ⌘Q・最後の窓を閉じる時の確認（O4）。値は settings.json の `confirm_quit`。
            .child(self.segmented_row_with(
                "confirm_quit",
                i18n::t!("settings.pref_confirm_quit"),
                Some(i18n::t!("settings.pref_confirm_quit_sub")),
                &[
                    ("running", i18n::t!("settings.confirm_quit_running")),
                    ("never", i18n::t!("settings.confirm_quit_never")),
                ],
                &settings.confirm_quit,
                false,
                cx,
            ))
            // worktree 削除の確認。値は settings.json の `confirm_worktree_delete`。
            // 削除ダイアログの「次回から確認しない」で切った値をここで戻せる。
            .child(self.toggle_row(
                "confirm_worktree_delete",
                9,
                i18n::t!("settings.pref_confirm_worktree_delete"),
                Some(i18n::t!("settings.pref_confirm_worktree_delete_sub")),
                settings.confirm_worktree_delete,
                cx,
            ))
            // エージェントの作業中はスリープさせない（O13）。値は settings.json の `keep_awake`。
            // 止める手段を持つ OS（mac の caffeinate / Windows の SetThreadExecutionState /
            // Linux の systemd-inhibit）だけに出す。
            .when(
                cfg!(any(
                    target_os = "macos",
                    target_os = "windows",
                    target_os = "linux"
                )),
                |group| {
                    group.child(self.segmented_row_with(
                        "keep_awake",
                        i18n::t!("settings.pref_keep_awake"),
                        None,
                        &[
                            ("working", i18n::t!("settings.keep_awake_working")),
                            ("off", i18n::t!("settings.keep_awake_off")),
                        ],
                        &settings.keep_awake,
                        false,
                        cx,
                    ))
                },
            )
            .child(self.segmented_row(
                "agent_tabs_view",
                i18n::t!("settings.pref_tabs_view"),
                &[
                    ("bar", i18n::t!("settings.tabs_view_bar")),
                    ("list", i18n::t!("settings.tabs_view_list")),
                ],
                &settings.agent_tabs_view,
                cx,
            ))
            .child(self.segmented_row(
                "work_tabs_position",
                i18n::t!("settings.pref_tabs_position"),
                &[
                    ("top", i18n::t!("settings.tabs_position_top")),
                    ("left", i18n::t!("settings.tabs_position_left")),
                ],
                &settings.work_tabs_position,
                cx,
            ))
            .child(self.stepper_row_with_sub(
                "agent_idle_stop_minutes",
                i18n::t!("settings.pref_agent_idle_stop"),
                i18n::t!("settings.pref_agent_idle_stop_sub"),
                settings.agent_idle_stop_minutes as f64,
                0.0,
                240.0,
                5.0,
                cx,
            ))
            // `ne terminal send`（CLI から端末へ打つ）の許可。既定 off（送った文字はそのまま実行される）。
            // `ne` の節はシムを置けない OS で隠れるが、送信は IPC なので OS を問わずここに置く。
            .child(self.toggle_row(
                "allow_terminal_send",
                7,
                i18n::t!("settings.pref_allow_terminal_send"),
                Some(i18n::t!("settings.pref_allow_terminal_send_sub")),
                settings.allow_terminal_send,
                cx,
            ))
            .child(self.chat_group(settings, cx))
    }

    /// 分数のステッパー（副題つき）。`stepper_row` は副題を持てないので、説明が要る物だけこちら。
    #[allow(clippy::too_many_arguments)]
    fn stepper_row_with_sub(
        &self,
        key: &'static str,
        label: String,
        sub: String,
        value: f64,
        min: f64,
        max: f64,
        step: f64,
        cx: &mut Context<Self>,
    ) -> Div {
        let control = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(self.stepper_button(key, (key, 0), "−", (value - step).max(min), true, cx))
            .child(
                div()
                    .min_w(px(28.))
                    .text_size(px(12.5))
                    .text_color(self.theme.fg0)
                    .child(SharedString::from(format!("{}", value as i64))),
            )
            .child(self.stepper_button(key, (key, 1), "+", (value + step).min(max), true, cx))
            .into_any_element();
        self.pref_row_with_keywords(&[key], label, Some(sub), control)
    }

    /// Chat モードの設定（`docs/CHAT.md` §2.2 / §4.1）: 置き場・自動停止・カスタム指示。
    fn chat_group(&self, settings: &Settings, cx: &mut Context<Self>) -> Div {
        let theme = self.theme.clone();
        let small_button = |id: &'static str, label: String| {
            div()
                .id(id)
                .px(px(8.))
                .py(px(3.))
                .rounded(px(5.))
                .border_1()
                .border_color(theme.border)
                .text_size(px(11.))
                .text_color(theme.fg1)
                .cursor_pointer()
                .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                .child(SharedString::from(label))
        };
        let directory = settings.chat.directory.trim().to_string();
        let directory_control = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                small_button(
                    "chat-directory-pick",
                    i18n::t!("settings.chat_directory_pick"),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|view, _, _window, cx| view.pick_chat_directory(cx)),
                ),
            )
            .when(!directory.is_empty(), |row| {
                row.child(
                    small_button(
                        "chat-directory-reset",
                        i18n::t!("settings.chat_directory_reset"),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|view, _, _window, cx| {
                            let result = set_nested_user_value(
                                cx,
                                "chat",
                                "directory",
                                serde_json::Value::String(String::new()),
                            );
                            view.report_save(result, cx);
                            cx.notify();
                        }),
                    ),
                )
            })
            .into_any_element();
        let idle = settings.chat.idle_stop_minutes as f64;
        let idle_button = |id: (&'static str, usize), glyph: &'static str, target: f64| {
            div()
                .id(id)
                .size(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .border_1()
                .border_color(theme.border)
                .text_size(px(13.))
                .text_color(theme.fg1)
                .cursor_pointer()
                .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                .child(glyph)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, _, _window, cx| {
                        let result = set_nested_user_value(
                            cx,
                            "chat",
                            "idle_stop_minutes",
                            serde_json::json!(target as i64),
                        );
                        view.report_save(result, cx);
                        cx.notify();
                    }),
                )
        };
        let idle_control = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(idle_button(("chat-idle", 0), "−", (idle - 5.0).max(0.0)))
            .child(
                div()
                    .min_w(px(28.))
                    .text_size(px(12.5))
                    .text_color(theme.fg0)
                    .child(SharedString::from(format!("{}", idle as i64))),
            )
            .child(idle_button(("chat-idle", 1), "+", (idle + 5.0).min(240.0)))
            .into_any_element();
        let instructions = settings.chat.instructions.trim();
        let instructions_sub = if instructions.is_empty() {
            i18n::t!("settings.chat_instructions_none")
        } else {
            let head: String = instructions.chars().take(60).collect();
            if instructions.chars().count() > 60 {
                format!("{head}…")
            } else {
                head
            }
        };
        let instructions_control = small_button(
            "chat-instructions-edit",
            i18n::t!("settings.open_json_button"),
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _, _window, cx| cx.emit(SettingsViewEvent::OpenSettingsJson)),
        )
        .into_any_element();
        // 行を先に組む（検索中は当たった数が分かる）。1 行も当たらなければ組ごと外す（O27）。
        let hits_before = self.search_hits.get();
        let rows = [
            self.pref_row(
                i18n::t!("settings.chat_directory"),
                Some(if directory.is_empty() {
                    i18n::t!("settings.chat_directory_default")
                } else {
                    directory.clone()
                }),
                directory_control,
            ),
            self.pref_row(
                i18n::t!("settings.chat_idle_stop"),
                Some(i18n::t!("settings.chat_idle_stop_sub")),
                idle_control,
            ),
            self.pref_row(
                i18n::t!("settings.chat_instructions"),
                Some(instructions_sub),
                instructions_control,
            ),
        ];
        let empty = self.searching() && self.search_hits.get() == hits_before;
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .pt(px(14.))
            .child(
                div()
                    .px(px(2.))
                    .text_size(px(11.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme.fg2)
                    .child(SharedString::from(i18n::t!("settings.chat_heading"))),
            )
            .children(rows)
            .when(empty, |group| group.hidden())
    }

    /// ターミナルの配色ファイル（O25）: 選ぶ… / 既定に戻す。副題は今のファイル名（無ければ既定）。
    fn terminal_color_scheme_row(&self, settings: &Settings, cx: &mut Context<Self>) -> Div {
        let theme = self.theme.clone();
        let small_button = |id: &'static str, label: String| {
            div()
                .id(id)
                .px(px(8.))
                .py(px(3.))
                .rounded(px(5.))
                .border_1()
                .border_color(theme.border)
                .text_size(px(11.))
                .text_color(theme.fg1)
                .cursor_pointer()
                .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                .child(SharedString::from(label))
        };
        let current = settings.terminal_color_scheme.trim().to_string();
        let control = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                small_button(
                    "terminal-color-scheme-pick",
                    i18n::t!("settings.terminal_color_scheme_pick"),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|view, _, _window, cx| view.pick_terminal_color_scheme(cx)),
                ),
            )
            .when(!current.is_empty(), |row| {
                row.child(
                    small_button(
                        "terminal-color-scheme-reset",
                        i18n::t!("settings.terminal_color_scheme_reset"),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|view, _, _window, cx| {
                            let result = set_user_value(
                                cx,
                                "terminal_color_scheme",
                                serde_json::Value::String(String::new()),
                            );
                            view.report_save(result, cx);
                            cx.notify();
                        }),
                    ),
                )
            })
            .into_any_element();
        let sub = if current.is_empty() {
            i18n::t!("settings.terminal_color_scheme_default")
        } else {
            std::path::Path::new(&current)
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or(current)
        };
        self.pref_row_with_keywords(
            &[
                "terminal_color_scheme",
                "ghostty",
                "iterm",
                "windows terminal",
            ],
            i18n::t!("settings.pref_terminal_color_scheme"),
            Some(sub),
            control,
        )
    }

    /// Ghostty から取り込む（O45・H14）: Ghostty の設定の書体・大きさ・カーソル・配色をターミナルの設定へ。
    fn ghostty_import_row(&self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme.clone();
        let control = div()
            .id("terminal-ghostty-import")
            .px(px(8.))
            .py(px(3.))
            .rounded(px(5.))
            .border_1()
            .border_color(theme.border)
            .text_size(px(11.))
            .text_color(theme.fg1)
            .cursor_pointer()
            .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
            .child(SharedString::from(i18n::t!("settings.ghostty_import")))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, _, _window, cx| view.import_ghostty(cx)),
            )
            .into_any_element();
        self.pref_row_with_keywords(
            &[
                "ghostty",
                "import",
                "terminal_font_family",
                "terminal_color_scheme",
            ],
            i18n::t!("settings.pref_ghostty_import"),
            Some(i18n::t!("settings.pref_ghostty_import_sub")),
            control,
        )
    }

    /// Ghostty の設定を読んで、見つかった物だけをユーザーの settings.json に書く（O45・H14）。
    fn import_ghostty(&mut self, cx: &mut Context<Self>) {
        let imported = settings_core::ghostty::read().map(|(_, imported)| imported);
        self.apply_ghostty_import(imported, cx);
    }

    /// 読んだ結果を 1 回で書いて、何を持ってきたかを知らせる（`None` = 設定が無かった）。
    fn apply_ghostty_import(
        &mut self,
        imported: Option<settings_core::ghostty::GhosttyTerminal>,
        cx: &mut Context<Self>,
    ) {
        let Some(imported) = imported else {
            cx.emit(SettingsViewEvent::Notice(
                i18n::t!("settings.ghostty_not_found").into(),
            ));
            return;
        };
        let mut values = Vec::new();
        let mut items = Vec::new();
        if let Some(family) = imported.font_family {
            values.push(("terminal_font_family", serde_json::Value::String(family)));
            items.push(i18n::t!("settings.ghostty_item_font"));
        }
        if let Some(size) = imported.font_size {
            values.push(("terminal_font_size", serde_json::json!(size)));
            items.push(i18n::t!("settings.ghostty_item_size"));
        }
        if let Some(cursor) = imported.cursor {
            values.push((
                "terminal_cursor",
                serde_json::Value::String(cursor.to_string()),
            ));
            items.push(i18n::t!("settings.ghostty_item_cursor"));
        }
        if let Some(scheme) = imported.color_scheme {
            values.push((
                "terminal_color_scheme",
                serde_json::Value::String(scheme.display().to_string()),
            ));
            items.push(i18n::t!("settings.ghostty_item_colors"));
        }
        if values.is_empty() {
            cx.emit(SettingsViewEvent::Notice(
                i18n::t!("settings.ghostty_nothing").into(),
            ));
            return;
        }
        match set_user_values(cx, values) {
            Ok(()) => cx.emit(SettingsViewEvent::Notice(
                i18n::t!("settings.ghostty_imported", "items" => items.join("・")).into(),
            )),
            Err(error) => cx.emit(SettingsViewEvent::SaveFailed(save_failure_message(&error))),
        }
        cx.notify();
    }

    /// 手元のターミナルのシェル（O25）: 選ぶ…（shell のピッカー）/ 既定に戻す。副題は今のシェル。
    fn terminal_shell_row(&self, settings: &Settings, cx: &mut Context<Self>) -> Div {
        let theme = self.theme.clone();
        let small_button = |id: &'static str, label: String| {
            div()
                .id(id)
                .px(px(8.))
                .py(px(3.))
                .rounded(px(5.))
                .border_1()
                .border_color(theme.border)
                .text_size(px(11.))
                .text_color(theme.fg1)
                .cursor_pointer()
                .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                .child(SharedString::from(label))
        };
        let current = settings.terminal_shell.trim().to_string();
        let control = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                small_button(
                    "terminal-shell-pick",
                    i18n::t!("settings.terminal_shell_pick"),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _window, cx| cx.emit(SettingsViewEvent::PickShell)),
                ),
            )
            .when(!current.is_empty(), |row| {
                row.child(
                    small_button(
                        "terminal-shell-reset",
                        i18n::t!("settings.terminal_shell_reset"),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|view, _, _window, cx| {
                            let result = set_user_value(
                                cx,
                                "terminal_shell",
                                serde_json::Value::String(String::new()),
                            );
                            view.report_save(result, cx);
                            cx.notify();
                        }),
                    ),
                )
            })
            .into_any_element();
        let sub = if current.is_empty() {
            i18n::t!("settings.terminal_shell_default")
        } else {
            current
        };
        self.pref_row_with_keywords(
            &["terminal_shell", "shell", "zsh", "bash", "fish", "pwsh"],
            i18n::t!("settings.pref_terminal_shell"),
            Some(sub),
            control,
        )
    }

    /// ターミナルの配色ファイルを選ぶ（Ghostty のテーマ・Windows Terminal の JSON・`.itermcolors`）。
    fn pick_terminal_color_scheme(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(SharedString::from(i18n::t!(
                "settings.terminal_color_scheme_pick"
            ))),
        });
        cx.spawn(async move |view, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let updated = view.update(cx, |view, cx| {
                let result = set_user_value(
                    cx,
                    "terminal_color_scheme",
                    serde_json::Value::String(path.display().to_string()),
                );
                view.report_save(result, cx);
                cx.notify();
            });
            if let Err(error) = updated {
                eprintln!("ターミナルの配色を保存できない: {error:#}");
            }
        })
        .detach();
    }

    /// チャットの置き場をフォルダ選択ダイアログで決める。既にあるチャットのフォルダは動かさない
    /// （置き場が変わるのは、これから作るチャットだけ）。
    fn pick_chat_directory(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(SharedString::from(i18n::t!("settings.chat_directory_pick"))),
        });
        cx.spawn(async move |view, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = view.update(cx, |view, cx| {
                        let result = set_nested_user_value(
                            cx,
                            "chat",
                            "directory",
                            serde_json::Value::String(path.display().to_string()),
                        );
                        view.report_save(result, cx);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }
}

/// 通知音のセグメント（同梱の猫の声 → システム音 → オフ）。
/// 完了 / 入力待ちの 2 行で同じ並びを使う＝場面ごとに別の声を当てられる。
/// ラベルの無い声は id をそのまま出す（声を増やしたとき、文言待ちで選べなくならないように）。
/// Captain ボタンを押した後の `captain_agent` の値。任命中の同じエージェント = 解任（`null`）、
/// それ以外 = そのエージェントへ任命（別の Captain からの交代も 1 押し）。
fn next_captain_value(label: &str, current: Option<&str>) -> serde_json::Value {
    if current == Some(label) {
        serde_json::Value::Null
    } else {
        serde_json::Value::String(label.to_string())
    }
}

/// 数の設定の ± が押した時に書く値（−, +）。刻みの目盛りへ寄せる（12.5 から − で 12・+ で 13。
/// 目盛りの上の値はそのまま 1 刻み）。範囲の外へは出ない。
fn stepper_targets(value: f64, min: f64, max: f64, step: f64) -> (f64, f64) {
    let decrease = (((value - step) / step).ceil() * step).max(min);
    let increase = (((value + step) / step).floor() * step).min(max);
    (decrease, increase)
}

fn sound_options() -> Vec<(&'static str, String)> {
    let mut options: Vec<(&'static str, String)> = settings_core::SOUND_VOICES
        .iter()
        .map(|voice| {
            let label = match *voice {
                "nya" => i18n::t!("settings.sound_nya"),
                "nyaan" => i18n::t!("settings.sound_nyaan"),
                "mew" => i18n::t!("settings.sound_mew"),
                other => other.to_string(),
            };
            (*voice, label)
        })
        .collect();
    options.push(("system", i18n::t!("settings.sound_system")));
    options.push(("off", i18n::t!("settings.sound_off")));
    options
}

impl EventEmitter<SettingsViewEvent> for SettingsView {}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 開いた時に予約された vendor CLI 調査を、実際に描かれたこの瞬間に 1 回だけ蹴る。
        if self.availability_pending {
            self.probe_availability(cx);
        }
        // 「コネクタ」を初めて見た瞬間に 1 回だけ確かめる（設定を開くたびに claude を起こさない）。
        if self.page == SettingsPage::Mcp {
            self.ensure_connectors(cx);
        }
        #[cfg(feature = "remote-preview")]
        if self.remote_preview_only {
            return div()
                .id("remote-preview")
                .size_full()
                .font_family("IBM Plex Sans JP")
                .text_size(px(12.5))
                .bg(self.theme.bg1)
                .p(px(28.))
                .child(self.remote_section(cx));
        }
        // スマホ連携のページが見えている間は、登録済みの端末を読み直し続ける。
        if self.page == SettingsPage::Remote {
            self.refresh_remote_devices_if_stale(cx);
        }
        let theme = self.theme.clone();
        let settings = get(cx);
        let onboarding = !settings.onboarded;
        // 初回は器（ナビ）を出さない — 上から順に読ませたいので 1 枚スクロールのまま（UI-SPEC §12）。
        if onboarding {
            let body = self.onboarding_body(&settings, cx);
            return div()
                .id("settings-scroll")
                .size_full()
                .overflow_y_scroll()
                .bg(theme.bg1)
                .child(
                    div()
                        .flex()
                        .justify_center()
                        .px(px(28.))
                        .py(px(24.))
                        .child(body),
                );
        }

        // 2 ペイン: 左 = スクロールしないナビ列 / 右 = 選ばれた 1 ページだけのスクロール面。
        // 設定が増えてもナビに 1 行足すだけで済み、縦に伸び続けない（UI-SPEC §12）。
        div()
            .id("settings-pane")
            .relative()
            .size_full()
            .flex()
            .bg(theme.bg1)
            .child(self.nav_column(cx))
            .child(
                div()
                    .id("settings-scroll")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.page_scroll)
                    .child(
                        div().flex().justify_center().px(px(28.)).py(px(24.)).child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(14.))
                                .w_full()
                                .max_w(px(680.))
                                .child(if self.searching() {
                                    self.search_results(&settings, cx)
                                } else {
                                    self.page_body(self.page, &settings, cx)
                                }),
                        ),
                    ),
            )
            .children(self.render_launch_editor(cx))
            .children(self.render_add_agent(&settings, cx))
            .children(self.render_connector_detail(&settings, cx))
            .children(self.render_connection_editor(cx))
    }
}

/// 絞り込みチップに並べる出所（**necoder の設定 → 発見の 3 本**の順）。
const MCP_SOURCES: [acp_client::mcp::McpSource; 4] = [
    acp_client::mcp::McpSource::Necoder,
    acp_client::mcp::McpSource::Codex,
    acp_client::mcp::McpSource::ClaudeCode,
    acp_client::mcp::McpSource::Cursor,
];

/// 出所の表示名。キーを literal で並べる（動的に組むと locales の書き忘れに気づけない）。
fn mcp_source_label(source: acp_client::mcp::McpSource) -> String {
    match source {
        acp_client::mcp::McpSource::Necoder => i18n::t!("settings.mcp_source_necoder"),
        acp_client::mcp::McpSource::Codex => i18n::t!("settings.mcp_source_codex"),
        acp_client::mcp::McpSource::ClaudeCode => i18n::t!("settings.mcp_source_claude"),
        acp_client::mcp::McpSource::Cursor => i18n::t!("settings.mcp_source_cursor"),
    }
}

/// エージェントのロゴ（在庫の svg をブランド色で・無ければモノグラムの角丸）。26px の枠に揃える。
fn agent_logo(icon: Option<&'static str>, monogram: String, brand: u32) -> gpui::AnyElement {
    match icon {
        Some(path) => div()
            .flex_none()
            .size(px(26.))
            .flex()
            .items_center()
            .justify_center()
            .child(svg().path(path).size(px(20.)).text_color(gpui::rgb(brand)))
            .into_any_element(),
        None => div()
            .flex_none()
            .size(px(26.))
            .rounded(px(7.))
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgb(brand))
            .text_size(px(12.))
            .font_weight(FontWeight::BOLD)
            .text_color(gpui::white())
            .child(SharedString::from(monogram))
            .into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// O16: エージェントの出し入れ（並びを保つ・戻すと消える）と、表示名からの引き当て。
    /// **既定は全部オフ**（2026-10-19）。
    #[test]
    fn agents_are_turned_off_and_on_by_id() {
        let catalog = agent_catalog_for(&Settings::default());
        assert!(
            !label_enabled_in(&Settings::default(), &catalog, "Claude Code"),
            "既定はオフ"
        );
        let on = toggled_enabled_agents(&["grok".to_string()], "kimi");
        assert_eq!(on, vec!["grok".to_string(), "kimi".to_string()]);
        assert_eq!(
            toggled_enabled_agents(&on, "grok"),
            vec!["kimi".to_string()]
        );
        let mut settings = Settings {
            enabled_agents: on,
            ..Settings::default()
        };
        let catalog = agent_catalog_for(&settings);
        assert!(label_enabled_in(&settings, &catalog, "Kimi CLI"));
        assert!(!label_enabled_in(&settings, &catalog, "Codex"));
        assert!(
            label_enabled_in(&settings, &catalog, "Someone Else"),
            "カタログに無い名前は外さない"
        );
        // 足したエージェント（H1）も id で出し入れする（表示名から id を引く）。
        settings.agent_servers.insert(
            "dsh".to_string(),
            settings_core::AgentServerSetting::Custom {
                name: Some("DeepSeek Harness".to_string()),
                command: "dsh-acp".to_string(),
                args: Vec::new(),
                env: Default::default(),
            },
        );
        let catalog = agent_catalog_for(&settings);
        assert!(!label_enabled_in(&settings, &catalog, "DeepSeek Harness"));
        settings.enabled_agents.push("dsh".to_string());
        assert!(label_enabled_in(&settings, &catalog, "DeepSeek Harness"));
    }

    #[test]
    fn account_login_quotes_the_folder_for_the_shell() {
        assert_eq!(
            account_login_command(
                "CLAUDE_CONFIG_DIR",
                Path::new("/Users/me/Library/Application Support/necoder/accounts/claude/account-2"),
                "claude auth login"
            ),
            "CLAUDE_CONFIG_DIR='/Users/me/Library/Application Support/necoder/accounts/claude/account-2' claude auth login"
        );
        assert_eq!(
            account_login_command("CODEX_HOME", Path::new("/tmp/it's"), "codex login"),
            "CODEX_HOME='/tmp/it'\\''s' codex login",
            "単引用符は閉じて逃がしてから開き直す"
        );
    }

    #[test]
    fn steppers_snap_to_their_step() {
        assert_eq!(
            stepper_targets(12.5, 8.0, 32.0, 1.0),
            (12.0, 13.0),
            "半端な値は目盛りへ"
        );
        assert_eq!(stepper_targets(13.0, 8.0, 32.0, 1.0), (12.0, 14.0));
        assert_eq!(
            stepper_targets(8.0, 8.0, 32.0, 1.0),
            (8.0, 9.0),
            "下の端より下へは出ない"
        );
        assert_eq!(stepper_targets(32.0, 8.0, 32.0, 1.0), (31.0, 32.0));
        assert_eq!(stepper_targets(40.0, 0.0, 100.0, 10.0), (30.0, 50.0));
    }

    #[test]
    fn search_needs_every_word_somewhere() {
        let haystacks = ["自動保存", "編集を止めてから保存する", "auto_save"];
        assert!(search_matches("保存", &haystacks));
        assert!(search_matches("AUTO", &haystacks), "大文字小文字は無視");
        assert!(
            search_matches("自動 止めて", &haystacks),
            "語はどの欄に在ってもよい"
        );
        assert!(
            !search_matches("自動 フォント", &haystacks),
            "全部の語が要る"
        );
        assert!(!search_matches("   ", &haystacks), "空白だけは検索ではない");
    }

    /// 設定の検索（O27）: 行で当てるページは当たった行だけ数え、当たらないページは出さない。
    /// ほかのページはページ名で当てる。ページを開くと検索は消える。
    #[gpui::test]
    fn search_lists_matching_settings_across_pages(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "necoder-settings-search-{}.json",
            std::process::id()
        ));
        std::fs::write(&path, r#"{ "onboarded": true }"#).expect("seed");
        cx.update(|cx| init(Some(path.clone()), None, cx));
        let (view, cx) = cx.add_window_view(|_window, cx| {
            let mut view = SettingsView::new(Theme::dark(), gpui::red(), cx);
            // 描画で実 CLI を調べに行かない。
            view.availability_pending = false;
            view
        });
        let search = |query: &str, cx: &mut gpui::VisualTestContext| {
            view.update(cx, |view, cx| {
                view.search
                    .update(cx, |search, cx| search.set_plain_text(query, cx))
            });
            cx.run_until_parked();
            view.update(cx, |view, cx| {
                let settings = get(cx);
                view.search_sections(&settings, cx)
                    .into_iter()
                    .map(|(page, _, hits)| (page, hits))
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(
            search("preview_tabs", cx),
            vec![(SettingsPage::Preferences, 1)],
            "settings.json のキーでも当たる・当たらないページは出さない"
        );
        assert_eq!(search("tab_size preview", cx), Vec::new(), "全部の語が要る");
        assert!(
            search("MCP", cx).contains(&(SettingsPage::Mcp, 1)),
            "行を持たないページはページ名で当てる"
        );
        view.update(cx, |view, cx| {
            assert!(view.searching());
            view.open_page(SettingsPage::Mcp, cx);
            assert!(!view.searching(), "ページを開くと検索は消える");
            assert_eq!(view.page, SettingsPage::Mcp);
            assert!(view.search.read(cx).plain_text().is_empty());
        });
        std::fs::remove_file(&path).ok();
    }

    /// 削除ダイアログの「次回から確認しない」で切った確認（`confirm_worktree_delete: false`）を、
    /// 「動作とエディタ」の行で戻せる。戻した値は settings.json に残る。
    #[gpui::test]
    fn the_worktree_delete_confirmation_can_be_turned_back_on(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "necoder-settings-worktree-delete-{}.json",
            std::process::id()
        ));
        std::fs::write(
            &path,
            r#"{ "onboarded": true, "confirm_worktree_delete": false }"#,
        )
        .expect("seed");
        cx.update(|cx| init(Some(path.clone()), None, cx));
        let (view, cx) = cx.add_window_view(|_window, cx| {
            let mut view = SettingsView::new(Theme::dark(), gpui::red(), cx);
            view.availability_pending = false;
            view
        });
        view.update(cx, |view, cx| {
            view.search.update(cx, |search, cx| {
                search.set_plain_text("confirm_worktree_delete", cx)
            })
        });
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            let settings = get(cx);
            assert!(!settings.confirm_worktree_delete);
            let hits = view
                .search_sections(&settings, cx)
                .into_iter()
                .map(|(page, _, hits)| (page, hits))
                .collect::<Vec<_>>();
            assert_eq!(
                hits,
                vec![(SettingsPage::Preferences, 1)],
                "「動作とエディタ」に行がある"
            );
            view.set_pref_bool("confirm_worktree_delete", true, cx);
            assert!(get(cx).confirm_worktree_delete, "その場で効く");
        });
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("読める")).expect("JSON");
        assert_eq!(saved["confirm_worktree_delete"], true, "設定に残る");
        std::fs::remove_file(&path).ok();
    }

    /// O16: エージェントのページで、使う / 使わないと権限の既定を変え、覚えているモードを忘れる。
    /// どの状態でも描ける（レイアウトで落ちない）。
    #[gpui::test]
    fn the_agents_page_turns_agents_off_and_sets_the_permission_default(
        cx: &mut gpui::TestAppContext,
    ) {
        let path = std::env::temp_dir().join(format!(
            "necoder-settings-agents-{}.json",
            std::process::id()
        ));
        std::fs::write(
            &path,
            r#"{ "onboarded": true,
                "agent_config_defaults": { "claude": { "mode": "plan" }, "qwen": { "mode": "yolo" } } }"#,
        )
        .expect("seed");
        cx.update(|cx| init(Some(path.clone()), None, cx));
        let (view, cx) = cx.add_window_view(|_window, cx| {
            let mut view = SettingsView::new(Theme::dark(), gpui::red(), cx);
            view.availability_pending = false;
            view
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update(cx, |view, cx| {
            view.toggle_agent_enabled("kimi", cx);
            assert_eq!(get(cx).enabled_agents, vec!["kimi".to_string()]);
            // オンにするとログインの確かめ（実の CLI）を予約する。テストでは起こさない。
            view.availability_pending = false;
            view.forget_remembered_mode("qwen", cx);
            assert!(!get(cx).agent_config_defaults.contains_key("qwen"));
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update(cx, |view, cx| {
            view.availability_pending = false;
            view.choose_permission_default("bypass", cx);
            let settings = get(cx);
            assert_eq!(settings.agent_permission_default, "bypass");
            assert!(
                settings.agent_config_defaults.is_empty(),
                "選ぶと覚えているモードを全部消す"
            );
            view.toggle_agent_enabled("kimi", cx);
            assert!(get(cx).enabled_agents.is_empty(), "戻せる");
            view.availability_pending = false;
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        std::fs::remove_file(&path).ok();
    }

    /// O16: 起動の上書きを画面から書く（環境変数だけ → 自分のコマンド → 既定に戻す）。
    #[gpui::test]
    fn the_launch_override_is_written_from_the_agents_page(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "necoder-settings-launch-{}.json",
            std::process::id()
        ));
        std::fs::write(&path, r#"{ "onboarded": true }"#).expect("seed");
        cx.update(|cx| init(Some(path.clone()), None, cx));
        let (view, cx) = cx.add_window_view(|_window, cx| {
            let mut view = SettingsView::new(Theme::dark(), gpui::red(), cx);
            view.availability_pending = false;
            view
        });
        let set =
            |view: &mut SettingsView, which: &str, text: &str, cx: &mut Context<SettingsView>| {
                let editor = view.launch_editor.as_ref().expect("開いている");
                let field = match which {
                    "command" => editor.command.clone(),
                    "args" => editor.args.clone(),
                    _ => editor.env.clone(),
                };
                field.update(cx, |field, cx| field.set_plain_text(text, cx));
            };
        view.update_in(cx, |view, window, cx| {
            view.open_launch_editor("codex".into(), "Codex".into(), window, cx);
            set(view, "env", "CODEX_HOME=/opt/codex", cx);
            view.save_launch_editor(cx);
            assert!(view.launch_editor.is_none(), "書けたら閉じる");
            assert_eq!(
                get(cx).agent_servers.get("codex"),
                Some(&settings_core::AgentServerSetting::Registry {
                    name: None,
                    env: [("CODEX_HOME".to_string(), "/opt/codex".to_string())].into()
                })
            );

            view.open_launch_editor("codex".into(), "Codex".into(), window, cx);
            assert_eq!(
                view.launch_editor
                    .as_ref()
                    .map(|editor| editor.env.read(cx).plain_text()),
                Some("CODEX_HOME=/opt/codex".to_string()),
                "今の値を欄に入れて開く"
            );
            view.set_launch_custom(true, cx);
            view.save_launch_editor(cx);
            assert!(
                view.launch_editor
                    .as_ref()
                    .is_some_and(|editor| editor.error.is_some()),
                "コマンドが空なら書かない"
            );
            set(view, "command", "codex-acp", cx);
            set(view, "args", "--verbose\n\n--color never", cx);
            view.save_launch_editor(cx);
            match get(cx).agent_servers.get("codex") {
                Some(settings_core::AgentServerSetting::Custom { command, args, .. }) => {
                    assert_eq!(command, "codex-acp");
                    assert_eq!(
                        args,
                        &vec!["--verbose".to_string(), "--color never".to_string()]
                    );
                }
                other => panic!("自分のコマンドになっていない: {other:?}"),
            }
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update(cx, |view, cx| {
            view.reset_agent_launch("codex", cx);
            assert!(get(cx).agent_servers.get("codex").is_none(), "既定に戻す");
        });
        std::fs::remove_file(&path).ok();
    }

    /// H1: settings.json の `agent_servers` に新しい id を書くと、一覧（ピル・並べて比べる・設定の行）に
    /// 並ぶ。起動を変えても名前は保ち、「外す」で消える。既定のエージェントにしたものは外せない。
    #[gpui::test]
    fn a_custom_agent_is_listed_edited_and_removed(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "necoder-settings-custom-agent-{}.json",
            std::process::id()
        ));
        std::fs::write(
            &path,
            r#"{ "onboarded": true, "enabled_agents": ["dsh"],
                "agent_servers": {
                    "dsh": { "name": "DeepSeek Harness", "command": "definitely-not-dsh-acp",
                             "env": { "DEEPSEEK_MODEL": "v4" } },
                    "codex": { "type": "registry", "env": { "CODEX_HOME": "/x" } }
                } }"#,
        )
        .expect("seed");
        cx.update(|cx| init(Some(path.clone()), None, cx));
        cx.update(|cx| {
            let catalog = agent_catalog(cx);
            assert_eq!(
                catalog
                    .customs()
                    .iter()
                    .map(|custom| custom.label.as_str())
                    .collect::<Vec<_>>(),
                vec!["DeepSeek Harness"],
                "組み込みの id（codex）は上書きのまま・一覧を増やさない"
            );
            assert!(selectable_agent_labels(cx)
                .iter()
                .any(|label| label.as_ref() == "DeepSeek Harness"));
            assert_eq!(
                agent_by_label(cx, "DeepSeek Harness").map(|agent| agent.id().to_string()),
                Some("dsh".to_string())
            );
        });
        let binaries = std::env::temp_dir().join(format!(
            "necoder-settings-custom-agent-binaries-{}",
            std::process::id()
        ));
        let (view, cx) = cx.add_window_view(|_window, cx| {
            let mut view = SettingsView::new(Theme::dark(), gpui::red(), cx);
            view.availability_pending = false;
            // 外す時に消しに行く先も一時フォルダ（本物のデータの置き場に触らない）。
            view.agent_binary_root = Some(binaries.clone());
            view
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update_in(cx, |view, window, cx| {
            // 使わないにすると選べる一覧から消える（id で覚える）。
            view.toggle_agent_enabled("dsh", cx);
            assert!(get(cx).enabled_agents.is_empty());
            assert!(!selectable_agent_labels(cx)
                .iter()
                .any(|label| label.as_ref() == "DeepSeek Harness"));
            view.toggle_agent_enabled("dsh", cx);
            // 使うに戻すとログインの確かめ（実の CLI）を予約する。テストでは起こさない。
            view.availability_pending = false;

            // 起動を変えても name は残る。自分のコマンドの物には「環境変数を足す」の形が無い。
            view.open_launch_editor("dsh".into(), "DeepSeek Harness".into(), window, cx);
            let editor = view.launch_editor.as_ref().expect("開いている");
            assert!(editor.custom && !editor.registry_allowed && !editor.builtin);
            let args = editor.args.clone();
            args.update(cx, |field, cx| field.set_plain_text("--stdio", cx));
            view.save_launch_editor(cx);
            assert_eq!(
                get(cx).agent_servers.get("dsh"),
                Some(&settings_core::AgentServerSetting::Custom {
                    name: Some("DeepSeek Harness".to_string()),
                    command: "definitely-not-dsh-acp".to_string(),
                    args: vec!["--stdio".to_string()],
                    env: [("DEEPSEEK_MODEL".to_string(), "v4".to_string())].into(),
                })
            );

            // 既定・Captain だった物も外せる。既定は自動に戻り、Captain は任命が解ける。
            view.set_default_agent("DeepSeek Harness", cx);
            view.toggle_captain("DeepSeek Harness", None, cx);
            assert_eq!(get(cx).captain_agent.as_deref(), Some("DeepSeek Harness"));
            assert!(!default_agent_is_automatic(&get(cx), &agent_catalog(cx)));
            view.remove_custom_agent("dsh", cx);
            assert!(!get(cx).agent_servers.contains_key("dsh"), "外すと消える");
            assert_eq!(get(cx).captain_agent, None, "Captain の任命は解ける");
            assert!(
                default_agent_is_automatic(&get(cx), &agent_catalog(cx)),
                "一覧に無い名前の既定は自動"
            );
            assert!(agent_catalog(cx).customs().is_empty());
            assert!(
                get(cx).agent_servers.contains_key("codex"),
                "上書きは触らない"
            );
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        std::fs::remove_file(&path).ok();
    }

    /// #38 H2: 使う / 使わないは settings.json の `enabled_agents` に往復する（書いたファイルを読み直しても
    /// 同じ）。使わない物は composer に出さない。**最後の 1 つも・既定のエージェントも外せる**
    /// （全部オフ = AI 機能を使わない。断りのトーストは出さない・2026-10-09）。
    #[gpui::test]
    fn enabled_agents_round_trip_and_every_agent_can_be_turned_off(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "necoder-settings-last-agent-{}.json",
            std::process::id()
        ));
        std::fs::write(
            &path,
            r#"{ "onboarded": true, "default_agent": "DeepSeek Harness",
                "enabled_agents": ["dsh"],
                "agent_servers": {
                    "dsh": { "name": "DeepSeek Harness", "command": "definitely-not-dsh-acp" } } }"#,
        )
        .expect("seed");
        cx.update(|cx| init(Some(path.clone()), None, cx));
        let (view, cx) = cx.add_window_view(|_window, cx| {
            let mut view = SettingsView::new(Theme::dark(), gpui::red(), cx);
            view.availability_pending = false;
            view
        });
        let refusals = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        let record = refusals.clone();
        let _subscription = cx.update(|_window, cx| {
            cx.subscribe(&view, move |_, event: &SettingsViewEvent, _| {
                if let SettingsViewEvent::SaveFailed(message) = event {
                    record.borrow_mut().push(message.to_string());
                }
            })
        });
        let on_disk = |path: &Path| {
            SettingsStore::load(Some(path), None)
                .settings()
                .enabled_agents
                .clone()
        };
        view.update(cx, |view, cx| {
            // 使うのは dsh だけで、それが既定。それでも使わないにできる。
            assert_eq!(
                default_agent(cx).map(|agent| agent.id().to_string()),
                Some("dsh".to_string())
            );
            view.toggle_agent_enabled("dsh", cx);
            assert!(get(cx).enabled_agents.is_empty());
            assert!(
                on_disk(&path).is_empty(),
                "ファイルに書いて読み直しても同じ"
            );
            assert_eq!(
                default_agent(cx),
                None,
                "全部オフ = 既定のエージェントは無い"
            );
            assert!(
                !selectable_agent_labels(cx)
                    .iter()
                    .any(|label| label.as_ref() == "DeepSeek Harness"),
                "使わない物は composer に出さない"
            );
            assert_eq!(
                get(cx).default_agent,
                "DeepSeek Harness",
                "人が決めた既定は書き換えない（使うに戻せばまた既定）"
            );

            view.toggle_agent_enabled("dsh", cx);
            view.availability_pending = false;
            assert_eq!(on_disk(&path), vec!["dsh".to_string()], "戻せる");
            assert_eq!(
                default_agent(cx).map(|agent| agent.id().to_string()),
                Some("dsh".to_string()),
                "使うに戻すと、人が決めた既定に戻る"
            );
        });
        assert!(refusals.borrow().is_empty(), "断らない");
        std::fs::remove_file(&path).ok();
    }

    /// 既定のエージェントの決め方: 人が決めた物が使えるならそれ。空・使わないなら、ログインを確かめられた
    /// 組み込み → 足した物 → 使う物の先頭。全部オフなら無い。Captain を使わないにすると任命が解ける。
    #[test]
    fn the_default_agent_follows_the_switches() {
        let id = |agent: Option<acp_client::Agent>| agent.map(|agent| agent.id().to_string());
        let mut settings = Settings::default();
        assert_eq!(
            settings.default_agent, "",
            "組み込みの既定は自動（どれも必須にしない）"
        );
        let catalog = agent_catalog_for(&settings);
        assert_eq!(
            resolve_default_agent(&settings, &catalog, &["Codex"]),
            None,
            "既定は全部オフ = 既定のエージェントは無い（入れて使うにしてから）"
        );
        settings.enabled_agents = acp_client::AGENTS
            .iter()
            .map(|agent| agent.id.to_string())
            .collect();
        assert!(default_agent_is_automatic(&settings, &catalog));
        assert_eq!(
            id(resolve_default_agent(&settings, &catalog, &[])),
            Some("claude".to_string()),
            "何も入っていなければ一覧の先頭"
        );
        assert_eq!(
            id(resolve_default_agent(&settings, &catalog, &["Codex"])),
            Some("codex".to_string()),
            "Codex だけ入っているなら Codex"
        );

        settings.default_agent = "Codex".to_string();
        assert!(!default_agent_is_automatic(&settings, &catalog));
        assert_eq!(
            id(resolve_default_agent(&settings, &catalog, &["Claude Code"])),
            Some("codex".to_string()),
            "人が決めた既定はログインの有無で動かさない"
        );

        settings.enabled_agents.retain(|id| id != "codex");
        assert!(default_agent_is_automatic(&settings, &catalog));
        assert_eq!(
            id(resolve_default_agent(
                &settings,
                &catalog,
                &["Codex", "Kimi CLI"]
            )),
            Some("kimi".to_string()),
            "使わないにした既定は飛ばして、使える物から選ぶ"
        );

        settings.enabled_agents.clear();
        assert_eq!(resolve_default_agent(&settings, &catalog, &["Codex"]), None);

        settings.captain_agent = Some("Codex".to_string());
        assert!(releases_captain(&settings, &catalog, "codex"));
        assert!(!releases_captain(&settings, &catalog, "claude"));
    }

    /// #38 H2: AI エージェントのページは、このマシン・行を開いた所・SSH 先（偽の SSH 先 = 一時フォルダの
    /// 偽のホームで本物と同じ読み取りのシェルを流す）のどれでも描ける。SSH 先では、PATH のアダプタの版と
    /// ログインの跡（確かめない）・npx のキャッシュの版・API キーの環境変数を読む。SSH 先が閉じたら
    /// このマシンへ戻る。
    #[cfg(unix)]
    #[gpui::test]
    fn the_agents_page_shows_this_machine_and_an_ssh_host(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "necoder-settings-agent-hosts-{}.json",
            std::process::id()
        ));
        std::fs::write(
            &path,
            r#"{ "onboarded": true, "enabled_agents": ["claude", "codex", "dsh", "pi-acp"],
                "agent_servers": {
                    "pi-acp": { "type": "registry", "name": "pi ACP" },
                    "dsh": { "name": "DeepSeek Harness", "command": "dsh-acp", "args": ["--acp"] } } }"#,
        )
        .expect("seed");
        cx.update(|cx| init(Some(path.clone()), None, cx));
        let registry = acp_client::registry::parse(
            r#"{"version":"1.0.0","agents":[
              {"id":"claude-acp","name":"Claude Agent","version":"0.84.0","description":"",
               "distribution":{"npx":{"package":"@agentclientprotocol/claude-agent-acp@0.84.0"}}},
              {"id":"codex-acp","name":"Codex","version":"2.1.0","description":"",
               "distribution":{"npx":{"package":"@agentclientprotocol/codex-acp@2.1.0"}}},
              {"id":"pi-acp","name":"pi ACP","version":"0.0.34","description":"",
               "distribution":{"npx":{"package":"pi-acp@0.0.34"}}}
            ]}"#,
        )
        .expect("見本を読める");
        let (view, cx) = cx.add_window_view(|_window, cx| {
            let mut view = SettingsView::new(Theme::dark(), gpui::red(), cx);
            view.availability_pending = false;
            view
        });
        view.update(cx, |view, cx| {
            view.registry = Some(std::sync::Arc::new(registry.clone()));
            let mut facts = acp_client::readiness::HostFacts::default();
            for name in ["node", "npx", "claude", "codex"] {
                facts
                    .commands
                    .insert(name.to_string(), format!("/usr/local/bin/{name}"));
            }
            facts.npm_versions.insert(
                "@agentclientprotocol/codex-acp".to_string(),
                ["1.13.1".to_string()].into_iter().collect(),
            );
            view.local_facts = Some(facts);
            view.auth_states[0] = acp_client::AgentAuthState::Available;
            view.checking_agents = false;
            view.debug_expand_agent("codex", cx);
            assert_eq!(view.expanded_agent.as_deref(), Some("codex"));
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));

        view.update(cx, |view, cx| view.debug_use_fake_host("fake@dev-box", cx));
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            assert_eq!(view.agent_host.as_deref(), Some("ssh://fake@dev-box"));
            let Some(RemoteFacts::Ready(facts)) = view.remote_facts.get("ssh://fake@dev-box")
            else {
                panic!("偽の SSH 先を読めていない");
            };
            let catalog = agent_catalog(cx);
            let judge = |label: &str| {
                acp_client::readiness::assess(
                    &catalog.by_label(label).expect("一覧に在る"),
                    facts,
                    None,
                    None,
                    Some(&registry),
                )
            };
            let claude = judge("Claude Code");
            assert_eq!(
                claude.readiness,
                acp_client::readiness::Readiness::Unverified,
                "跡だけ（確かめない）"
            );
            assert_eq!(
                agents_page::version_text(&claude.version),
                Some(i18n::t!(
                    "settings.agent_version_path_behind",
                    "current" => "0.70.2",
                    "registry" => "0.84.0",
                    "command" => "claude-agent-acp"
                ))
            );
            assert_eq!(
                judge("Codex").readiness,
                acp_client::readiness::Readiness::Ready,
                "API キーの環境変数"
            );
            assert_eq!(
                agents_page::version_text(&judge("pi ACP").version),
                Some(i18n::t!(
                    "settings.agent_version_update",
                    "current" => "0.0.30",
                    "target" => "0.0.34"
                ))
            );
            assert_eq!(
                judge("DeepSeek Harness").readiness,
                acp_client::readiness::Readiness::Ready
            );
            view.debug_expand_agent("claude", cx);
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update(cx, |view, cx| {
            view.select_agent_host(None, cx);
            view.select_agent_host(Some("ssh://fake@dev-box".into()), cx);
            assert!(
                matches!(
                    view.remote_facts.get("ssh://fake@dev-box"),
                    Some(RemoteFacts::Ready(_))
                ),
                "読めた SSH 先へ戻る時は読み直さない（確かめ直すで読む）"
            );
            view.set_agent_hosts(Vec::new());
            assert_eq!(view.agent_host, None, "SSH 先が閉じたらこのマシンへ");
            assert!(view.remote_facts.is_empty());
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        std::fs::remove_file(&path).ok();
        std::fs::remove_dir_all(std::env::temp_dir().join(format!(
            "necoder-fake-ssh-{}-fake-dev-box",
            std::process::id()
        )))
        .ok();
    }

    /// 外す（H2-b）: 足したエージェントを外すと、落とした binary（`external_agents/binary/<id>`）を消す。
    /// 消す直前に settings.json を読み直し、同じ id がまだ書かれていれば（書き直した）消さない。
    /// リポジトリの `.necoder/settings.json` の `agent_servers` は読まない（issue #38 H3）ので、そこに
    /// 同じ id があっても使っていない＝消す。消す先は一時フォルダ（本物の置き場に触らない）。
    #[gpui::test]
    fn removing_an_added_agent_deletes_its_downloaded_binary(cx: &mut gpui::TestAppContext) {
        let root = std::env::temp_dir().join(format!(
            "necoder-settings-remove-binary-{}",
            std::process::id()
        ));
        std::fs::remove_dir_all(&root).ok();
        let binaries = root.join("binary");
        let distribution = acp_client::registry::BinaryDistribution {
            archive: "https://example.invalid/agent".to_string(),
            cmd: "./agent".to_string(),
            args: Vec::new(),
            env: Default::default(),
            sha256: None,
        };
        for id in ["amp-acp", "vtcode"] {
            acp_client::deploy::BinaryTarget {
                id,
                version: "1.0.0",
                platform: "darwin-aarch64",
                distribution: &distribution,
            }
            .deploy_with(&binaries, |_url: &str, destination: &Path| {
                std::fs::write(destination, "#!/bin/sh\n")
                    .map_err(|error| acp_client::deploy::DeployError::Io(error.to_string()))
            })
            .expect("置ける");
        }
        let project = root.join("project");
        std::fs::create_dir_all(project.join(".necoder")).expect("作れる");
        // リポジトリの設定にも vtcode がある（project 層の agent_servers は読まない＝使われていない）。
        std::fs::write(
            project.join(".necoder/settings.json"),
            r#"{ "agent_servers": { "vtcode": { "type": "registry", "name": "VT Code" } } }"#,
        )
        .expect("書ける");
        let user = root.join("settings.json");
        std::fs::write(
            &user,
            r#"{ "onboarded": true, "agent_servers": {
                "amp-acp": { "type": "registry", "name": "Amp" },
                "vtcode": { "type": "registry", "name": "VT Code" } } }"#,
        )
        .expect("書ける");
        cx.update(|cx| init(Some(user.clone()), Some(project.clone()), cx));
        let (view, cx) = cx.add_window_view(|_window, cx| {
            let mut view = SettingsView::new(Theme::dark(), gpui::red(), cx);
            view.availability_pending = false;
            view.agent_binary_root = Some(binaries.clone());
            view
        });
        view.update(cx, |view, cx| {
            view.remove_custom_agent("amp-acp", cx);
            // 消す直前に読み直した settings.json にまだ書かれている（別の書き手が書き直した）。
            let user_path = cx
                .try_global::<SettingsGlobal>()
                .and_then(|global| global.user_path.clone())
                .expect("user の設定");
            view.remove_custom_agent("vtcode", cx);
            settings_core::persist_agent_server(
                &user_path,
                "vtcode",
                Some(&settings_core::AgentServerSetting::Registry {
                    name: Some("VT Code".to_string()),
                    env: Default::default(),
                }),
            )
            .expect("書き直す");
        });
        cx.run_until_parked();
        assert!(!binaries.join("amp-acp").exists(), "外すと落とした物を消す");
        assert!(
            binaries.join("vtcode/1.0.0/darwin-aarch64/agent").exists(),
            "消す直前にまた書かれていた id は消さない"
        );
        cx.update(|_window, cx| {
            assert!(!get(cx).agent_servers.contains_key("amp-acp"));
            let project_only = SettingsStore::load(None, Some(&project));
            assert!(
                project_only.settings().agent_servers.is_empty(),
                "リポジトリの agent_servers は読まない"
            );
        });
        std::fs::remove_dir_all(&root).ok();
    }

    /// H2: 「エージェントを追加」はレジストリの全件を並べて検索でき、足すと settings.json の
    /// `agent_servers.<レジストリの id>` に `{"type": "registry", "name": …}` を書く。足した物は一覧に並ぶ。
    /// 組み込みのエージェントのレジストリの項目は「組み込み」で足せない。レジストリはキャッシュの写し
    /// （テストは手元の JSON を渡す・ネットワークへは行かない）。
    #[gpui::test]
    fn registry_agents_are_added_from_the_dialog(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "necoder-settings-add-agent-{}.json",
            std::process::id()
        ));
        std::fs::write(&path, r#"{ "onboarded": true }"#).expect("seed");
        cx.update(|cx| init(Some(path.clone()), None, cx));
        let registry = acp_client::registry::parse(
            r#"{"version":"1.0.0","agents":[
              {"id":"pi-acp","name":"pi ACP","version":"0.0.34","description":"ACP adapter for pi",
               "license":"MIT","distribution":{"npx":{"package":"pi-acp@0.0.34"}}},
              {"id":"amp-acp","name":"Amp","version":"0.9.0","description":"frontier coding agent",
               "distribution":{"binary":{"darwin-aarch64":{"archive":"https://example.invalid/a.tar.gz",
                                                           "cmd":"./amp-acp"}}}},
              {"id":"claude-acp","name":"Claude Agent","version":"0.81.0","description":"",
               "distribution":{"npx":{"package":"@agentclientprotocol/claude-agent-acp@0.81.0"}}}
            ]}"#,
        )
        .expect("見本を読める");
        let (view, cx) = cx.add_window_view(|_window, cx| {
            let mut view = SettingsView::new(Theme::dark(), gpui::red(), cx);
            view.availability_pending = false;
            view
        });
        view.update_in(cx, |view, window, cx| {
            view.registry = Some(std::sync::Arc::new(registry.clone()));
            view.open_add_agent(window, cx);
            let search = view.add_agent.as_ref().expect("開いている").search.clone();
            search.update(cx, |search, cx| search.set_plain_text("npx pi", cx));
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update(cx, |view, cx| {
            let query = view.add_agent.as_ref().expect("開いている").query.clone();
            assert_eq!(query, "npx pi", "打った語で絞る");
            assert_eq!(
                registry
                    .search(&query)
                    .iter()
                    .map(|agent| agent.id.as_str())
                    .collect::<Vec<_>>(),
                vec!["pi-acp"]
            );
            view.add_registry_agent("pi-acp", "pi ACP", cx);
            assert_eq!(
                get(cx).agent_servers.get("pi-acp"),
                Some(&settings_core::AgentServerSetting::Registry {
                    name: Some("pi ACP".to_string()),
                    env: Default::default(),
                })
            );
            assert!(
                get(cx).enabled_agents == vec!["pi-acp".to_string()],
                "足した物は使うにする（使わないのまま一覧に並べない）"
            );
            assert!(agent_by_label(cx, "pi ACP").is_some(), "一覧に並ぶ");
            assert!(view.add_agent.is_some(), "続けて足せるよう開いたまま");
            // 組み込みのエージェントのレジストリの項目は足しても一覧を増やさない。
            assert!(acp_client::custom::builtin_for_registry_id("claude-acp").is_some());
            view.close_add_agent(cx);
            assert!(view.add_agent.is_none());
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        std::fs::remove_file(&path).ok();
    }

    /// O45・H14: Ghostty から拾った物だけを 1 回で書いて知らせる。何も無い・設定が無い時は書かずに
    /// 知らせる。実物の置き場（ホーム・XDG）は読まない（読んだ結果を渡す）。
    #[gpui::test]
    fn ghostty_settings_are_imported_in_one_write(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "necoder-settings-ghostty-{}.json",
            std::process::id()
        ));
        std::fs::write(
            &path,
            r#"{ "onboarded": true, "terminal_cursor": "bar", "terminal_scrollback": 20000 }"#,
        )
        .expect("seed");
        cx.update(|cx| init(Some(path.clone()), None, cx));
        let (view, cx) = cx.add_window_view(|_window, cx| {
            let mut view = SettingsView::new(Theme::dark(), gpui::red(), cx);
            view.availability_pending = false;
            view
        });
        let notices = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        let record = notices.clone();
        let _subscription = cx.update(|_window, cx| {
            cx.subscribe(&view, move |_, event: &SettingsViewEvent, _| {
                if let SettingsViewEvent::Notice(message) = event {
                    record.borrow_mut().push(message.to_string());
                }
            })
        });
        let scheme = std::env::temp_dir().join("necoder-ghostty-theme");
        view.update(cx, |view, cx| {
            view.apply_ghostty_import(
                Some(settings_core::ghostty::GhosttyTerminal {
                    font_family: Some("Iosevka".to_string()),
                    font_size: Some(14.0),
                    cursor: Some("block"),
                    color_scheme: Some(scheme.clone()),
                }),
                cx,
            );
            let settings = get(cx);
            assert_eq!(settings.terminal_font_family, "Iosevka");
            assert_eq!(settings.terminal_font_size, 14.0);
            assert_eq!(settings.terminal_cursor, "block", "取り込んだ物で上書き");
            assert_eq!(settings.terminal_color_scheme, scheme.display().to_string());
            assert_eq!(
                settings.terminal_scrollback, 20000,
                "持ってこない物はそのまま"
            );
        });
        view.update(cx, |view, cx| {
            view.apply_ghostty_import(Some(settings_core::ghostty::GhosttyTerminal::default()), cx);
            view.apply_ghostty_import(None, cx);
            assert_eq!(get(cx).terminal_font_family, "Iosevka", "何も書かない");
        });
        let items = [
            "settings.ghostty_item_font",
            "settings.ghostty_item_size",
            "settings.ghostty_item_cursor",
            "settings.ghostty_item_colors",
        ]
        .map(|key| i18n::translate(key))
        .join("・");
        assert_eq!(
            *notices.borrow(),
            vec![
                i18n::t!("settings.ghostty_imported", "items" => items),
                i18n::t!("settings.ghostty_nothing"),
                i18n::t!("settings.ghostty_not_found"),
            ]
        );
        std::fs::remove_file(&path).ok();
    }

    /// 表示言語（O27）: 設定を変えるとその場で切り替わり、「OS に合わせる」は値を消す（null）。
    #[gpui::test]
    fn the_display_language_follows_the_setting(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "necoder-settings-locale-{}.json",
            std::process::id()
        ));
        std::fs::write(&path, r#"{ "onboarded": true }"#).expect("seed");
        // i18n の言語はプロセスで 1 つ。並んで走る他のテストの翻訳を変えないよう、当てる処理を記録に差し替える。
        let applied = std::rc::Rc::new(std::cell::RefCell::new(Vec::<Option<String>>::new()));
        let record = applied.clone();
        cx.update(|cx| {
            init(Some(path.clone()), None, cx);
            follow_locale_with(cx, move |locale| {
                record.borrow_mut().push(locale.map(str::to_string))
            });
        });
        let (view, cx) = cx.add_window_view(|_window, cx| {
            let mut view = SettingsView::new(Theme::dark(), gpui::red(), cx);
            view.availability_pending = false;
            view
        });
        view.update(cx, |view, cx| view.set_pref_string("locale", "en", cx));
        view.update(cx, |view, cx| view.set_pref_string("locale", "ja", cx));
        view.update(cx, |view, cx| view.set_pref_string("locale", "ja", cx));
        view.update(cx, |view, cx| {
            view.set_pref_string("locale", LOCALE_FOLLOW_OS, cx);
            assert_eq!(get(cx).locale, None, "OS に合わせる = 値を消す");
        });
        assert_eq!(
            *applied.borrow(),
            vec![Some("en".to_string()), Some("ja".to_string()), None],
            "変わった時だけ・押した瞬間に当てる（同じ値の押し直しでは当て直さない）"
        );
        let text = std::fs::read_to_string(&path).expect("read");
        assert!(!text.contains(LOCALE_FOLLOW_OS), "{text}");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn captain_button_appoints_switches_and_dismisses() {
        // 未任命 → 任命
        assert_eq!(
            next_captain_value("Claude Code", None),
            serde_json::Value::String("Claude Code".to_string())
        );
        // 別の Captain からの交代
        assert_eq!(
            next_captain_value("Codex", Some("Claude Code")),
            serde_json::Value::String("Codex".to_string())
        );
        // 任命中の同じエージェント → 解任
        assert_eq!(
            next_captain_value("Claude Code", Some("Claude Code")),
            serde_json::Value::Null
        );
    }

    #[test]
    fn necoder_skill_row_offers_update_before_install() {
        use agent_skills::StubState::{Current, Foreign, Missing, Outdated};
        // 古い版が 1 つでもあれば「更新があります」（無い置き場も同じボタンで置く）。
        assert_eq!(
            necoder_skill_action(&[Current, Outdated]),
            NecoderSkillAction::Update
        );
        assert_eq!(
            necoder_skill_action(&[Outdated, Missing]),
            NecoderSkillAction::Update
        );
        assert_eq!(
            necoder_skill_action(&[Missing, Current]),
            NecoderSkillAction::Install
        );
        assert_eq!(
            necoder_skill_action(&[Current, Current]),
            NecoderSkillAction::Installed
        );
        // 人が書いた SKILL.md は設定画面からは上書きしない（注記だけ）。
        assert_eq!(
            necoder_skill_action(&[Foreign]),
            NecoderSkillAction::Nothing
        );
        assert_eq!(
            necoder_skill_action(&[Current, Foreign]),
            NecoderSkillAction::Nothing
        );
        assert_eq!(necoder_skill_action(&[]), NecoderSkillAction::Nothing);
    }

    #[test]
    fn dismissed_captain_reads_back_as_unappointed() {
        // 解任は `null` を書く。読み戻すと未任命（None）になること＝ Fleet が「任命する」に戻る。
        let store = settings_core::SettingsStore::from_json_layers(&[
            settings_core::DEFAULT_SETTINGS_JSON,
            r#"{ "captain_agent": "Claude Code" }"#,
            r#"{ "captain_agent": null }"#,
        ])
        .expect("マージできる");
        assert_eq!(store.settings().captain_agent, None);
    }

    /// 読めない settings.json に書き手が触らなかった時の知らせ: どのファイルか + 理由を出す。
    #[test]
    fn save_failure_names_the_unreadable_file_and_the_reason() {
        let dir = std::env::temp_dir().join(format!(
            "necoder-settings-save-failure-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("settings.json");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let broken = "{ \"theme\": \"necoder-light\", }";
        std::fs::write(&path, broken).expect("seed");
        let error = persist_user_value(&path, "submit_on_enter", serde_json::Value::Bool(true))
            .expect_err("壊れたファイルには書かない");
        let message = save_failure_message(&error);
        assert!(message.contains("settings.json"), "{message}");
        assert!(message.contains("trailing comma"), "{message}");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), broken);

        // プロジェクトの設定（色の保存先）は `.necoder/settings.json` と分かる名前で出す。
        let project = dir.join(".necoder").join("settings.json");
        std::fs::create_dir_all(project.parent().expect("親")).expect("mkdir");
        std::fs::write(&project, "{ // メモ\n}").expect("seed");
        let error = persist_user_value(&project, "color", serde_json::json!("#ff0000"))
            .expect_err("壊れたファイルには書かない");
        assert!(save_failure_message(&error).contains(".necoder/settings.json"));

        // 読めないのではなく書けなかった時は別の文（理由つき）。
        let other = anyhow::anyhow!("disk full");
        assert!(save_failure_message(&other).contains("disk full"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
