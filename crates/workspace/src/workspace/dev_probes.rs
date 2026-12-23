use crate::workspace::*;

// ── 開発用プローブ API（debug build 限定） ──
// NECODER_* 環境変数からオフスクリーン検証を駆動するための入口だけを置く。
// 全 item が `#[cfg(debug_assertions)]`。本番コードをここに置かない（release に混ざる）。

impl Workspace {
    /// 開発用: Agent タブの改名モーダルを開く（offscreen 検証・#4）。
    #[cfg(debug_assertions)]
    pub fn debug_tab_rename(&mut self, cx: &mut Context<Self>) {
        if !self.chrome.show_right {
            self.chrome.show_right = true;
        }
        self.agent_panel
            .update(cx, |panel, cx| panel.debug_start_rename(cx));
        cx.notify();
    }

    /// 開発用: Agent パネルの composer の `/` 補完を開く（`NECODER_SLASH_PROBE`・O2 の offscreen 検証）。
    /// `fake` = 偽のコマンド一覧を流し込む（`NECODER_SLASH_PROBE_FAKE=1`）。
    #[cfg(debug_assertions)]
    pub fn debug_slash_probe(
        &mut self,
        text: &str,
        fake: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.chrome.show_right {
            self.chrome.show_right = true;
        }
        self.agent_panel.update(cx, |panel, cx| {
            panel.debug_slash_probe(text, fake, window, cx)
        });
        cx.notify();
    }

    /// 開発用: composer の `!`（シェルモード・#37）を offscreen で確かめる（`NECODER_SHELL_PROBE`）。
    /// 本物の経路で見本のコマンドを走らせ、`!` の行・composer のヒント・添える予定のチップを写す。
    /// `expanded` = 長い出力を開いておく / `chat` = フォルダの無いチャット（走らせずに理由を出す）/
    /// `chat-folder` = 見本の会話でフォルダを作ったチャットで走らせる。
    #[cfg(debug_assertions)]
    pub fn debug_shell_probe(&mut self, mode: &str, window: &mut Window, cx: &mut Context<Self>) {
        match mode {
            "chat" | "chat-folder" => {
                self.set_chat_mode(true, window, cx);
                if let Some(panel) = self.chat_panel() {
                    panel.update(cx, |panel, cx| {
                        if mode == "chat-folder" {
                            panel.debug_seed_chat(cx);
                        }
                        panel.debug_shell_probe(mode, window, cx);
                    });
                }
            }
            _ => {
                if !self.chrome.show_right {
                    self.chrome.show_right = true;
                }
                self.agent_panel
                    .update(cx, |panel, cx| panel.debug_shell_probe(mode, window, cx));
            }
        }
        cx.notify();
    }

    /// 開発用: 使用量（O11）を offscreen で確かめる（`NECODER_USAGE_PROBE`・`;` 区切りで順に実行）。
    ///
    /// `limits` / `near` / `blocked` = いまのスレッドにレート制限を流す（本番と同じ `on_event`）/
    /// `codex` = Codex の値を置き場へ直接入れる（**codex app-server は起こさない**）/
    /// `keys` = 同じ Claude Code の別の鍵（SSH 先・別の置き場・認証に関わる env だけが違う物）の値を置く /
    /// `codex-loading` / `codex-failed` = Codex の読み取りの途中 / 失敗の行 /
    /// `seed` = 隔離した DB（`NECODER_HOME` の時だけ）へ直近 12 日分の使用量を書く（報告の無いターンを含む）/
    /// `popover` = チップを押したのと同じにポップオーバーを開く（Codex は訊かない）/ `stats` = 統計の画面。
    #[cfg(debug_assertions)]
    pub fn debug_usage_probe(
        &mut self,
        commands: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for command in commands
            .split(';')
            .map(str::trim)
            .filter(|command| !command.is_empty())
        {
            match command {
                "limits" | "near" | "blocked" => {
                    if !self.chrome.show_right {
                        self.chrome.show_right = true;
                    }
                    self.agent_panel
                        .update(cx, |panel, cx| panel.debug_seed_rate_limits(command, cx));
                }
                "codex" => agent_panel::usage::debug_seed_codex_limits(cx),
                // 同じ Claude Code の別の鍵（SSH 先・別の置き場・認証に関わる env）の値（R08）。
                "keys" => agent_panel::usage::debug_seed_other_keys(cx),
                "codex-loading" => agent_panel::usage::debug_set_codex_read(
                    agent_panel::usage::CodexRead::Loading,
                    cx,
                ),
                "codex-failed" => agent_panel::usage::debug_set_codex_read(
                    agent_panel::usage::CodexRead::Failed(SharedString::from(
                        "codex account authentication required to read rate limits",
                    )),
                    cx,
                ),
                "seed" => self.debug_seed_usage_rows(),
                "popover" => {
                    let anchor = window.viewport_size().width - px(300.);
                    self.open_usage_popover(anchor, false, window, cx);
                }
                "stats" => self.open_usage_stats(&UsageStats, window, cx),
                other => eprintln!("NECODER_USAGE_PROBE: 未知のコマンド {other}"),
            }
        }
        cx.notify();
    }

    /// 開発用: 直近 12 日分の使用量を台帳へ書く（`NECODER_USAGE_PROBE=seed`）。本物の DB を汚さないよう、
    /// `NECODER_HOME` で隔離している時だけ書く。報告の無いターンも混ぜる（R08 の `—` / `≥` の検証）:
    /// 今日の Claude の最後のターンはトークンなし・2 日前の Claude の最初のターンはコストなし・
    /// 1 日前の Codex はトークンの報告が 1 つも無い。
    #[cfg(debug_assertions)]
    fn debug_seed_usage_rows(&self) {
        if std::env::var_os("NECODER_HOME").is_none() {
            eprintln!(
                "NECODER_USAGE_PROBE=seed: NECODER_HOME が無いので書かない（本物の DB を守る）"
            );
            return;
        }
        let Some(storage) = self.persistence.storage.as_ref() else {
            eprintln!("NECODER_USAGE_PROBE=seed: DB が無い");
            return;
        };
        let now = agent_panel::now_unix_ms();
        const HOUR: i64 = 3_600_000;
        for day in 0..12_i64 {
            let turns = [
                (
                    "Claude Code",
                    3 + day % 4,
                    38_000 + day * 5_300,
                    Some(0.42 + day as f64 * 0.11),
                ),
                ("Codex", (day % 3) + 1, 21_000 + (day % 5) * 9_000, None),
            ];
            for (agent, count, tokens, cost) in turns {
                if agent == "Codex" && day % 4 == 3 {
                    continue; // Codex を使わなかった日
                }
                for turn in 0..count {
                    let tokens_reported =
                        !(day == 0 && agent == "Claude Code" && turn == count - 1)
                            && !(day == 1 && agent == "Codex");
                    let cost_reported = !(day == 2 && agent == "Claude Code" && turn == 0);
                    let record = storage::TurnUsageRecord {
                        thread_id: format!("probe-{agent}"),
                        agent: agent.to_string(),
                        ended_at: now - day * 24 * HOUR - turn * HOUR,
                        tokens: tokens_reported.then(|| storage::TurnTokenCounts {
                            input: tokens as u64 / 4,
                            output: tokens as u64 / 4,
                            cached_read: tokens as u64 / 2,
                            cached_write: 0,
                            total: tokens as u64,
                        }),
                        cost_usd: cost
                            .filter(|_| cost_reported)
                            .map(|cost| cost / count as f64),
                        session_cost_usd: None,
                    };
                    if let Err(error) = storage.record_turn_usage(&record) {
                        eprintln!("NECODER_USAGE_PROBE=seed: 書けない: {error:#}");
                        return;
                    }
                }
            }
        }
    }

    /// 開発用: スレッドに各状態を仕込んで開く（タブ/beacon/フッター/レールの状態表示を offscreen で検証・#）。
    #[cfg(debug_assertions)]
    /// 開発用: 擬似 tear-off を直接駆動（枠外ドロップ相当の座標 → 新窓生成まで・M13）。
    /// 実マウスの枠外リリースは自動化できないため、tear_off_rail_item の経路を機械検証する。
    #[cfg(debug_assertions)]
    pub fn debug_tear_off(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let before = cx.windows().len();
        let index = self.project_sessions.active;
        self.tear_off_rail_item(index, point(px(-120.), px(200.)), window, cx);
        println!("tearoff: windows {} -> {}", before, cx.windows().len());
    }

    pub fn debug_set_activities(&mut self, cx: &mut Context<Self>) {
        if !self.chrome.show_right {
            self.chrome.show_right = true;
        }
        self.agent_panel
            .update(cx, |panel, cx| panel.debug_set_activities(cx));
        // ニュースフィード（P2）の描画検証: 実遷移が積むのと同じ写像（news_text_for_phase）でデモ行を積む。
        if self.notifications.news.is_empty() {
            let statuses = self.agent_panel.read(cx).statuses();
            let demo = [
                (
                    TaskPhase::Blocked,
                    Some("workspace.rs への書き込みを許可しますか"),
                ),
                (
                    TaskPhase::ReviewReady,
                    Some("全 21 test green。次は P2 へ。"),
                ),
                (
                    TaskPhase::Failed,
                    Some("cargo check 2 エラー（notify 8.2 API 変更）"),
                ),
                (TaskPhase::Working, None),
            ];
            for (index, (phase, digest)) in demo.into_iter().enumerate() {
                let (kind, text) = Self::news_text_for_phase(phase, digest);
                let (color, title) = statuses
                    .get(index % statuses.len().max(1))
                    .map(|status| (status.color, status.name.clone()))
                    .unwrap_or((self.theme.fg2, SharedString::from("Task")));
                self.push_news(kind, color, title, text, None);
            }
        }
        cx.notify();
    }

    /// 開発用: Fleet を開いて、アクティブなスレッドへ選択肢付きの質問を届ける（O12: 質問待ちが
    /// 要対応・トースト・statusbar の待ち表示に出るかの撮影。質問は実際の経路を通る）。
    #[cfg(debug_assertions)]
    pub fn debug_question_probe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.chrome.fleet_mode {
            self.toggle_fleet_mode(&ToggleFleet, window, cx);
        }
        let panel = self.agent_panel.clone();
        panel.update(cx, |panel, cx| panel.debug_ask_question(cx));
    }

    /// 開発用: スレッド履歴（⌘⇧H・O15）を offscreen で検証する（`NECODER_HISTORY_PROBE`・`;` 区切り）。
    ///
    /// `open`（`1` も同じ）= 開く / `seed` = 隔離した DB（`NECODER_HOME` の時だけ）へ見本のスレッドを書く /
    /// `query:<語>` = 入力に語を入れる / `select:<n>` = 選べる行の n 番目を選ぶ / `confirm` = ⏎ /
    /// `close` = 閉じる / `count` = 区分ごとの件数を stderr へ（題は出さない）/
    /// `handoff` = いまのスレッドを「新しいセッションで続ける」/
    /// `menu` = いまのスレッドの右クリックメニューを開く /
    /// `linkmenu:<相対パス>` = transcript のリンクの右クリックメニューをそのファイルで開く。
    #[cfg(debug_assertions)]
    pub fn debug_history_probe(
        &mut self,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (name, argument) = command.split_once(':').unwrap_or((command, ""));
        match name {
            "open" | "1" => self.open_thread_history(&ThreadHistory, window, cx),
            "seed" => self.debug_seed_history(),
            "query" => self.debug_history_query(argument, cx),
            "select" => match argument.parse::<usize>() {
                Ok(target) => self.debug_history_select(target, cx),
                Err(error) => eprintln!("NECODER_HISTORY_PROBE: select の番号が読めない: {error}"),
            },
            "confirm" => self.debug_history_confirm(window, cx),
            "close" => self.close_thread_history(window, cx),
            "count" => eprintln!(
                "NECODER_HISTORY_PROBE count: {}",
                self.debug_history_counts()
            ),
            "handoff" => {
                let panel = self.agent_panel.clone();
                let continued = panel.update(cx, |panel, cx| {
                    let index = panel.active_thread();
                    panel.continue_in_new_session(index, cx)
                });
                if !continued {
                    eprintln!("NECODER_HISTORY_PROBE: handoff できない（会話が無い・実行中）");
                }
            }
            "menu" => {
                let panel = self.agent_panel.clone();
                let position = point(window.viewport_size().width - px(380.), px(76.));
                panel.update(cx, |panel, cx| {
                    let index = panel.active_thread();
                    panel.debug_open_thread_menu(index, position, cx)
                });
            }
            "linkmenu" => {
                let panel = self.agent_panel.clone();
                let position = point(window.viewport_size().width - px(380.), px(220.));
                let path = self
                    .active_worktree()
                    .map(|worktree| worktree.root().join(argument))
                    .unwrap_or_else(|| PathBuf::from(argument));
                panel.update(cx, |panel, cx| {
                    panel.debug_open_link_menu(path, position, cx)
                });
            }
            other => eprintln!("NECODER_HISTORY_PROBE: 未知のコマンド {other}"),
        }
        cx.notify();
    }

    /// 開発用（`NECODER_HISTORY_PROBE=seed`）: いまのプロジェクト・Chat・開いていない Task に見本の会話を
    /// 書く（全文検索が 3 つの場所を横断することを見せる）。本物の DB を汚さないよう `NECODER_HOME` の時だけ。
    #[cfg(debug_assertions)]
    fn debug_seed_history(&self) {
        if std::env::var_os("NECODER_HOME").is_none() {
            eprintln!(
                "NECODER_HISTORY_PROBE=seed: NECODER_HOME が無いので書かない（本物の DB を守る）"
            );
            return;
        }
        let Some(storage) = self.persistence.storage.as_ref() else {
            eprintln!("NECODER_HISTORY_PROBE=seed: DB が無い");
            return;
        };
        let Some(scope) = self
            .active_slot()
            .map(|slot| slot.task_space.id.as_str().to_string())
        else {
            eprintln!("NECODER_HISTORY_PROBE=seed: プロジェクトが無い");
            return;
        };
        let task_scope = "space-probe-rope-index".to_string();
        let now = agent_panel::now_unix_ms();
        let task = storage::TaskSpaceRecord {
            id: task_scope.clone(),
            repository_id: "probe".into(),
            root: PathBuf::from("/nonexistent/necoder-probe/rope-index"),
            branch: Some("task/rope-index".into()),
            title: "rope index".into(),
            kind: storage::SpaceKind::Task,
            phase: storage::TaskPhase::Working,
            base_oid: None,
            head_oid: None,
            result_summary: None,
            depends_on: Vec::new(),
            parent: None,
            created_at: now,
            updated_at: now,
        };
        if let Err(error) = storage.upsert_task_space(&task) {
            eprintln!("NECODER_HISTORY_PROBE=seed: TaskSpace を書けない: {error:#}");
        }
        let threads: [(&str, &str, i64, &str, &[(&str, &str)]); 4] = [
            (
                "probe-history-rope",
                "rope の境界バグ",
                2,
                scope.as_str(),
                &[
                    ("user", "rope の境界で落ちるバグを直して"),
                    ("step", "Edit src/rope.rs"),
                    (
                        "agent",
                        "境界値の扱いを直しました。rope の分割で末尾を 1 つ取りこぼしていました。",
                    ),
                ],
            ),
            (
                "probe-history-readme",
                "README の更新",
                5,
                scope.as_str(),
                &[
                    ("user", "README にインストール手順を足して"),
                    ("agent", "Homebrew と手動の 2 通りを書きました。"),
                ],
            ),
            (
                "probe-history-chat",
                "京都旅行の相談",
                8,
                chat_core::STORAGE_SCOPE,
                &[
                    ("user", "京都で rope ウェイに乗れる所は？"),
                    (
                        "agent",
                        "叡山ケーブルとロープウェイが比叡山へ続いています。",
                    ),
                ],
            ),
            (
                "probe-history-task",
                "索引の実装",
                1,
                task_scope.as_str(),
                &[
                    ("user", "Rope に行の索引を足して"),
                    ("agent", "Rope の行索引を B 木で持つようにしました。"),
                ],
            ),
        ];
        for (id, name, color, project, turns) in threads {
            if let Err(error) = storage.upsert_thread(
                id,
                name,
                color,
                project,
                None,
                Some("Claude Code"),
                None,
                12_400,
                200_000,
            ) {
                eprintln!("NECODER_HISTORY_PROBE=seed: スレッドを書けない: {error:#}");
                return;
            }
            for (role, content) in turns {
                if let Err(error) = storage.insert_turn(id, role, content) {
                    eprintln!("NECODER_HISTORY_PROBE=seed: 発話を書けない: {error:#}");
                    return;
                }
            }
        }
        if let Err(error) = storage.archive_thread("probe-history-readme") {
            eprintln!("NECODER_HISTORY_PROBE=seed: 閉じた印を書けない: {error:#}");
        }
    }

    /// 開発用: プロジェクト切替フラッシュを表示する（`NECODER_FLASH_PROBE` の描画検証）。
    #[cfg(debug_assertions)]
    pub fn debug_project_flash(&mut self, cx: &mut Context<Self>) {
        self.flash_project_name(cx);
    }

    /// 開発用: 管制タブの受入検証（P3・`NECODER_CONTROL_PROBE`）。5 つの擬似 TaskSpace
    /// （Working/Blocked/MergeReady/Failed/Planned）を合成する。worktree 実体は現 root を共有
    /// （描画検証専用）・SpaceId は probe 専用値・storage は渡さない＝**Git/DB へ一切書かない**。
    #[cfg(debug_assertions)]
    pub fn debug_seed_control(&mut self, cx: &mut Context<Self>) {
        let Some(base) = self.project_sessions.projects.first() else {
            return;
        };
        let host = base.worktree.host().clone();
        let root = base.worktree.root().to_path_buf();
        let base_color = base.color;
        let scenarios: [(&str, &str, TaskPhase, u8, Option<&str>); 5] = [
            ("認証リファクタ", "task/auth", TaskPhase::Working, 0, None),
            ("バグ #412", "task/fix-412", TaskPhase::Blocked, 1, None),
            (
                "LP 文言",
                "task/lp-copy",
                TaskPhase::MergeReady,
                2,
                Some("Conflict Radar: clean — ヒーロー節 ja/en"),
            ),
            (
                "依存更新",
                "task/deps",
                TaskPhase::Failed,
                3,
                Some("cargo check 失敗 (2) — notify 8.2 の API 変更"),
            ),
            ("リサーチ", "task/research", TaskPhase::Planned, 4, None),
        ];
        for (title, branch, phase, style, summary) in scenarios {
            let Ok(worktree) = Worktree::with_host(host.clone(), &root) else {
                continue;
            };
            let color = base_color; // 色モデル: Task はリポジトリ色を継承（スレッド色が ACP を識別）
            let mut slot = ProjectSlot {
                task_space: TaskSpace::for_worktree(&worktree, Some(branch)),
                name: SharedString::from(title.to_string()),
                branch: Some(branch.to_string()),
                remote_host: None,
                color,
                identity_color: None,
                worktree: Rc::new(worktree),
                explorer: ExplorerProject::default(),
                open_files: Vec::new(),
                active_file: 0,
                pinned_files: Vec::new(),
                icon: None,
                icon_image: None,
                worktree_branch: Some(branch.to_string()),
            };
            slot.task_space.id = SpaceId(format!("probe-{branch}"));
            slot.task_space.title = SharedString::from(title.to_string());
            slot.task_space.phase = phase;
            slot.task_space.result_summary = summary.map(SharedString::from);
            let session = Self::create_project_session(
                Some(&slot),
                self.theme.clone(),
                self.explorer_mode(cx),
                None,
                cx,
            );
            let news_color = slot.color;
            self.project_sessions.projects.push(slot);
            self.project_sessions.sessions.push(session);
            let index = self.project_sessions.projects.len() - 1;
            self.project_sessions.sessions[index]
                .agent_panel
                .update(cx, |panel, cx| panel.debug_set_state(style, cx));
            // ニュースにも実遷移と同じ写像でデモ行を積む（Planned/Working は静かに）。
            if matches!(
                phase,
                TaskPhase::Blocked | TaskPhase::MergeReady | TaskPhase::Failed
            ) {
                let digest = match style {
                    1 => Some("shell: cargo publish を実行してよいですか"),
                    _ => summary,
                };
                let (kind, text) = Self::news_text_for_phase(phase, digest);
                self.push_news(
                    kind,
                    news_color,
                    SharedString::from(title.to_string()),
                    text,
                    None,
                );
            }
        }
        self.chrome.fleet_mode = true;
        // 監督バーの ✳ 総括の描画検証（実生成は oneshot・ここは見た目の確認用）。
        self.control_summary = Some(SharedString::from(
            "バグ #412 の publish 許可が最優先 — deps の失敗は独立、LP 文言は radar clean で統合可能",
        ));
        self.ensure_fleet_clock(cx);
        cx.notify();
    }

    /// 開発用: worktree 削除の確認ダイアログを出す（2026-07-27）。**実際に git を数えさせる**ので、
    /// 「未コミット N ファイル / 未統合 N 件」がその場のリポジトリの真値で描かれる。
    /// `branch` を渡すとブランチごと削除の見た目になる。削除自体は実行しない（人が押すまで）。
    #[cfg(debug_assertions)]
    pub fn debug_worktree_delete(
        &mut self,
        mode: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // `worktree:2` のようにレール index を指定できる（未指定はアクティブ）。
        // dirty / 未統合コミットがある slot を狙って「失うものがある」表示を撮るため。
        let (mode, index) = match mode.split_once(':') {
            Some((mode, index)) => (mode, index.parse().unwrap_or(self.project_sessions.active)),
            None => (mode, self.project_sessions.active),
        };
        // 対象が linked worktree でなくても導線を撮れるように、削除行の出現条件だけ満たしておく。
        if let Some(slot) = self.project_sessions.projects.get_mut(index) {
            if slot.worktree_branch.is_none() {
                slot.worktree_branch = Some("task/probe".to_string());
            }
        }
        self.request_worktree_delete(index, mode == "branch", window, cx);
    }

    /// 開発用: 編隊の片付け UI を offscreen で検証する（2026-07-27）。
    /// `menu` = セル 0 の ⋯ メニューを開く / `terminal` = 下段をターミナルタブへ /
    /// `tall` = 下段を高さ 320px（ドラッグ結果と同じ状態）/ `close-all` = 全セルを × して残数を出す。
    /// 画面の組み立て（`;` 区切り）: `graph` / `formation` / `task:<n>`（統合先を除く n 本目の Task・1 始まり）/
    /// `side:<diff|terminal|files>`（その Task カードのサイドペイン。diff = 変更レビュー）/ `columns:<n>` / `pin` / `captain` /
    /// `filter:<語>` / `select:<n>`（O21）/ `creating`（O20 の作成中の行）/ `interrupted`（R09 の中断した行）/
    /// `compare:<n>`（O23）/ `recommend[:allow|deny|ask_human]`（承認待ちのカードの Captain の推薦・§5.5）/
    /// `integrate`（選択中の Task の「統合」を押す）/ `fleet`（Fleet に入る）。
    /// **実クリックの代わりに同じ入口を叩く**ので、経路（open → 実行）まで機械検証できる。
    #[cfg(debug_assertions)]
    pub fn debug_fleet_probe(
        &mut self,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // `;` 区切りで順に実行する（`graph;task:1;side:diff` のように 1 回の起動で画面を組み立てる）。
        if command.contains(';') {
            for part in command.split(';').filter(|part| !part.is_empty()) {
                self.debug_fleet_probe(part, window, cx);
            }
            return;
        }
        let (command, argument) = command.split_once(':').unwrap_or((command, ""));
        match command {
            // ブリッジの編隊図を開く / 閉じる（`NECODER_GRAPH=hub|tree|card` で表示を選ぶ）。
            "formation" => self.toggle_formation(window, cx),
            // n 本目の Task（統合先を除く・1 始まり）を舞台の選択にする。
            "task" => {
                let wanted = argument.parse::<usize>().unwrap_or(1).max(1);
                let target = self
                    .project_sessions
                    .projects
                    .iter()
                    .enumerate()
                    .filter(|(_, slot)| !slot.task_space.is_integration())
                    .nth(wanted - 1)
                    .map(|(index, _)| index);
                if let Some(index) = target {
                    self.switch_project(index, window, cx);
                }
            }
            // 選択中の Task のサイドペインを開く（diff / terminal / files・それ以外は閉じる）。
            "side" => {
                let index = self.project_sessions.active;
                let space = self.project_sessions.projects[index].task_space.id.clone();
                match argument {
                    "diff" => {
                        self.refresh_git_status_for(index, cx);
                        self.set_stage_side(index, Some(FleetPane::Diff { space }), cx);
                    }
                    "files" => self.set_stage_side(index, Some(FleetPane::Editor { space }), cx),
                    "terminal" => self.add_terminal_to_selected_task(cx),
                    _ => self.set_stage_side(index, None, cx),
                }
            }
            "columns" => {
                self.chrome.stage_columns = argument.parse::<usize>().unwrap_or(1).clamp(1, 3);
                cx.notify();
            }
            "pin" => {
                let index = self.project_sessions.active;
                let space = self.project_sessions.projects[index].task_space.id.clone();
                self.toggle_stage_pin(space, cx);
            }
            "captain" => self.focus_captain(&FocusCaptain, window, cx),
            // Captain の会話に見本（人の発話・台帳の知らせの灰色のカード・采配の本文）とトークンを仕込む
            // （FLEET-V2 §3.6 のカードと §5.6 の Captain バーのトークンの見た目・エージェントには送らない）。
            // 任命済みの時だけ（`"captain_agent"` を settings.json に書いて撮る）。
            "captain-transcript" => {
                let Some(integration) = self
                    .fleet_repository_key()
                    .and_then(|key| self.captain_integration_index(&key))
                else {
                    eprintln!("FLEET_PROBE: 統合先が開いていない");
                    return;
                };
                let Some((panel, thread)) = self.ensure_captain_thread(integration, cx) else {
                    eprintln!("FLEET_PROBE: Captain が未任命（settings.json の captain_agent）");
                    return;
                };
                let source = i18n::t!("captain.ledger_source");
                panel.update(cx, |panel, cx| {
                    panel.debug_seed_auto_prompts(thread, &source, cx)
                });
            }
            // Captain の分解案を 1 件、要対応に仕込む（FLEET-V2 §5.5 のカードの見た目・DB には書かない）。
            // `proposal:<n>` で行数（既定 2・2 行目は印を外した状態）。
            "proposal" => {
                let rows = argument
                    .parse::<usize>()
                    .unwrap_or(2)
                    .clamp(1, MAX_PROPOSED_TASKS);
                let Some(integration) = self
                    .project_sessions
                    .projects
                    .iter()
                    .position(|slot| slot.task_space.is_integration())
                else {
                    return;
                };
                let samples = [
                    (
                        "rope に置き換える",
                        "buffer を rope に置き換え、undo を Transaction 単位にする",
                        "cargo test -p editor_core が通る",
                        Some("crates/editor_core"),
                        Some("Claude Code"),
                    ),
                    (
                        "README の誤字",
                        "Calcurator を Calculator に直す",
                        "grep で Calcurator が 0 件",
                        Some("README.md"),
                        Some("Codex"),
                    ),
                    (
                        "割り算を足す",
                        "calc.py に divide を足す（0 で割ったら ValueError）",
                        "pytest が通る",
                        None,
                        None,
                    ),
                ];
                let tasks: Vec<ProposedTask> = samples
                    .iter()
                    .cycle()
                    .take(rows)
                    .map(|(title, goal, done_when, scope, agent)| ProposedTask {
                        title: title.to_string(),
                        goal: goal.to_string(),
                        done_when: done_when.to_string(),
                        scope: scope.map(str::to_string),
                        agent: agent.map(str::to_string),
                    })
                    .collect();
                let mut selected = vec![true; tasks.len()];
                if let Some(second) = selected.get_mut(1) {
                    *second = false;
                }
                let slot = &self.project_sessions.projects[integration];
                let record = storage::CaptainProposalRecord {
                    id: new_proposal_id(),
                    repository_id: slot.repository_key().to_string(),
                    root: slot.worktree.root().to_path_buf(),
                    note: Some(
                        "実装とテストは 1 本に束ねた。README は触る範囲が重ならないので別立て。"
                            .to_string(),
                    ),
                    tasks: serde_json::to_string(&tasks).unwrap_or_default(),
                    status: storage::ProposalStatus::Pending,
                    outcome: None,
                    created_at: 0,
                    resolved_at: None,
                };
                self.add_captain_proposal(
                    super::captain_proposals::CaptainProposal {
                        record,
                        tasks,
                        selected,
                    },
                    cx,
                );
            }
            // 承認待ちの最初の Task に Captain の推薦を仕込む（FLEET-V2 §5.5 の要対応カードの ✳ 行・DB には書かない）。
            // `recommend:allow|deny|ask_human`（既定 deny = CONTROL_PROBE の `cargo publish` に合う見立て）。
            "recommend" => self.debug_seed_captain_recommendation(argument, cx),
            // 1 本目の Task に ⚑ 帰属を付ける（分解案の承認で作られた Task の行の見た目）。
            "origin" => {
                if let Some(slot) = self
                    .project_sessions
                    .projects
                    .iter_mut()
                    .find(|slot| !slot.task_space.is_integration())
                {
                    slot.task_space.captain_origin = true;
                    cx.notify();
                }
            }
            // Fleet から Editor へ戻る（titlebar の `Editor` と同じ道）。戻った後の左カラムを撮る用。
            "editor" => {
                if self.chrome.fleet_mode {
                    self.toggle_fleet_mode(&ToggleFleet, window, cx);
                }
            }
            // Editor から Fleet へ入る（⌘⇧M と同じ道）。CONTROL_PROBE の擬似 Task を使わず、本物の
            // worktree の Task を撮る時に置く（2026-10-03）。
            "fleet" => {
                if !self.chrome.fleet_mode {
                    self.toggle_fleet_mode(&ToggleFleet, window, cx);
                }
            }
            // レールの「AI スレッド一覧」を押す（左カラムの herd ⇄ エクスプローラ）。
            "threads" => self.toggle_herd_sidebar(cx),
            // Fleet サイドバーの絞り込み欄に語を入れる（O21・欄は Task が 6 本以上か語がある時だけ出る）。
            "filter" => {
                let query = argument.to_string();
                self.chrome
                    .fleet_filter
                    .update(cx, |filter, cx| filter.set_plain_text(&query, cx));
            }
            // n 本目の Task（統合先を除く・1 始まり）を複数選択に足す（⌘ クリックと同じ・O21）。
            // `select:1;select:3` で選択の帯が出る。
            "select" => {
                let wanted = argument.parse::<usize>().unwrap_or(1).max(1);
                let space = self
                    .project_sessions
                    .projects
                    .iter()
                    .filter(|slot| !slot.task_space.is_integration())
                    .nth(wanted - 1)
                    .map(|slot| slot.task_space.id.clone());
                if let Some(space) = space {
                    self.toggle_fleet_selection(space, cx);
                }
            }
            // 外部の worktree（O21）の先頭を、サイドバーの「取り込む」と同じ入口（`adopt_worktree`）で取り込む。
            // サイドバーの一覧は背景で読むので、ここでは git に直接聞く。
            "adopt" => {
                let Some(key) = self.fleet_repository_key() else {
                    return;
                };
                let Some(index) = self.integration_slot_for(&key) else {
                    return;
                };
                let canonical =
                    |path: &Path| paths::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
                let slot = &self.project_sessions.projects[index];
                let host = slot.worktree.host().clone();
                let root = slot.worktree.root().to_path_buf();
                let rail: Vec<PathBuf> = self
                    .project_sessions
                    .projects
                    .iter()
                    .map(|slot| canonical(slot.worktree.root()))
                    .collect();
                let external = project::git_worktrees_on(host.as_ref(), &root)
                    .into_iter()
                    .skip(1)
                    .find(|worktree| !rail.contains(&canonical(&worktree.path)));
                if let Some(worktree) = external {
                    self.adopt_worktree(worktree.path, worktree.branch, None, cx);
                }
            }
            // 選択中の Task の「統合」を押す（次へ・要対応カードと同じ入口）。phase を merge_ready にしてから
            // 押す＝統合先の手元の変更で断る所・統合する所の見た目を撮る用（2026-10-03・本物の git merge が走る）。
            "integrate" => {
                let index = self.project_sessions.active;
                let slot = &mut self.project_sessions.projects[index];
                if slot.task_space.is_integration() {
                    eprintln!("FLEET_PROBE: 統合先が選ばれている（先に task:<n> で Task を選ぶ）");
                    return;
                }
                slot.task_space.phase = TaskPhase::MergeReady;
                let space = slot.task_space.id.clone();
                self.integrate_task(space, cx);
            }
            // ＋ Task の作成中の行を段ごとに仕込む（O20・worktree は作らない）。
            "creating" => self.debug_seed_task_creations(cx),
            // Captain の分解案の中断した行（前の起動で途中のまま終わった）を段ごとに仕込む（R09・DB には書かない）。
            "interrupted" => self.debug_seed_interrupted_rows(cx),
            // 並べて比べる（O23）: 先頭から n 本（2〜3）の Task を舞台に並べ、各カードの「変更」を開く
            // （fan-out が作り終えた時と同じ `show_fanout_on_stage`）。
            "compare" => {
                let count = argument.parse::<usize>().unwrap_or(2).clamp(2, 3);
                let targets: Vec<(usize, SpaceId)> = self
                    .project_sessions
                    .projects
                    .iter()
                    .enumerate()
                    .filter(|(_, slot)| !slot.task_space.is_integration())
                    .take(count)
                    .map(|(index, slot)| (index, slot.task_space.id.clone()))
                    .collect();
                self.seed_fleet_cells(cx);
                self.show_fanout_on_stage(
                    targets.iter().map(|(_, space)| space.clone()).collect(),
                    cx,
                );
                for (index, space) in targets {
                    self.set_stage_side(index, Some(FleetPane::Diff { space }), cx);
                }
            }
            "menu" => self.open_fleet_cell_menu(0, point(px(760.), px(210.)), cx),
            // セル 0 を拡大してヘッダのタイトルを改名開始（Cell site で入力欄が出る／herd と二重描画しない）。
            "rename" => {
                self.seed_fleet_cells(cx);
                if let Some(index) = self
                    .project_sessions
                    .projects
                    .iter()
                    .position(|slot| !slot.task_space.is_integration())
                {
                    self.chrome.stage_columns = 1;
                    self.start_task_rename(index, RenameSite::Cell, window, cx);
                }
            }
            // 中央をグリッド（系譜グラフ面）にして Task セルを seed する。CONTROL_PROBE の 5 slot が
            // セルヘッダで並ぶ（改名ダブルクリック・🗑 削除の描画検証用）。herd も左に出す。
            "graph" => {
                self.chrome.show_left = true;
                self.chrome.show_herd = true;
                self.seed_fleet_cells(cx);
                cx.notify();
            }
            // セルを 1 枚拡大（セルヘッダを最大サイズで撮る＝改名ダブルクリック/🗑 の確認）。
            "maximize" => {
                self.seed_fleet_cells(cx);
                self.chrome.stage_columns = 1;
                cx.notify();
            }
            "terminal" => self.set_fleet_bottom_view(FleetBottomView::Terminal, cx),
            "tall" => {
                self.chrome.bottom_height = 320.0;
                cx.notify();
            }
            // × を押した後にセルが復活しないこと（再シードの根治）を機械で確かめる。
            "close-all" => {
                while !self.chrome.fleet_cells.is_empty() {
                    self.close_fleet_cell(0, cx);
                }
                println!(
                    "fleet: cells after close-all = {}",
                    self.chrome.fleet_cells.len()
                );
            }
            // Task の変更から diff を開いたのと同じ入口（`TaskSpace::diff_base` を渡す）。
            // `task-diff:<root 相対パス>@<rev>` の rev は擬似 Task の base を上書きする
            // （CONTROL_PROBE の擬似 Task は開いた時点の HEAD を base に持つので、コミット済みの
            // 変更を撮るには Task を切った時点の commit に戻す）。
            other if other.starts_with("task-diff:") => {
                let spec = &other["task-diff:".len()..];
                let (relative, rev) = match spec.split_once('@') {
                    Some((relative, rev)) => (relative, Some(rev)),
                    None => (spec, None),
                };
                let Some(index) = self
                    .project_sessions
                    .projects
                    .iter()
                    .position(|slot| !slot.task_space.is_integration())
                else {
                    eprintln!("FLEET_PROBE: Task が無い（NECODER_CONTROL_PROBE=1 と一緒に使う）");
                    return;
                };
                let slot = &mut self.project_sessions.projects[index];
                if let Some(rev) = rev {
                    slot.task_space.base_oid = Some(rev.to_string());
                }
                let path = slot.worktree.root().join(relative);
                let base = slot.task_space.diff_base();
                self.switch_project(index, window, cx);
                self.open_diff_tab_for(path, None, base, window, cx);
            }
            other => eprintln!("FLEET_PROBE: 未知のコマンド {other}"),
        }
    }

    /// 開発用: ソース管理パネルを offscreen で検証する（`NECODER_GIT_PROBE`・`;` 区切りで順に実行）。
    ///
    /// `open` = パネルを開く / `row:<n>` = 変更（unstaged）の n 行目を押したのと同じ入口で diff を開く /
    /// `type:<文>` = メッセージ欄へ文字を入れる（貼り付けの後半と同じ `insert_text`。本物の
    /// クリップボードは触らない — ⌘V の経路は gpui テストが受け持つ）/ `commit` = ⌘⏎ と同じ入口 /
    /// `details` = 最後のトーストの「全文 ›」を押したのと同じ入口。
    #[cfg(debug_assertions)]
    pub fn debug_git_probe(&mut self, command: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (name, argument) = command.split_once(':').unwrap_or((command, ""));
        match name {
            "open" => {
                if !self.git_panel_open(cx) {
                    self.toggle_git_panel(&ToggleGitPanel, window, cx);
                }
            }
            "row" => {
                let index = argument.parse::<usize>().unwrap_or(0);
                let path = self
                    .git_panel
                    .read(cx)
                    .snapshot()
                    .changes
                    .iter()
                    .filter(|change| change.unstaged.is_some())
                    .nth(index)
                    .map(|change| change.path.clone());
                match path {
                    Some(path) => self.request_git_diff(path, cx),
                    None => eprintln!("GIT_PROBE: 変更の行 {index} が無い"),
                }
            }
            "type" => {
                self.focus_git_input(window, cx);
                let editor = self.git_panel.read(cx).message.clone();
                editor.update(cx, |editor, cx| editor.insert_text(argument, cx));
            }
            "commit" => self.submit_git_input(window, cx),
            "details" => self.debug_open_last_toast_details(window, cx),
            other => eprintln!("GIT_PROBE: 未知のコマンド {other}"),
        }
        cx.notify();
    }

    /// 開発用: 変更レビューを offscreen で検証する（`NECODER_REVIEW_PROBE`・`;` 区切りで順に実行）。
    ///
    /// `open` = パレット「Git: 変更をレビュー」と同じ入口 / `expand` = 最初の畳みを 1 段開く /
    /// `menu` = 比較の基準のメニューを開く /
    /// `head` = 基準を HEAD に / `branch:<名前>` / `commit:<rev>` / `ws` = 空白を無視の切替 /
    /// `reload` = 読み直す（↻）/ `close` = 変更レビューのタブを × と同じ入口で閉じ、閉じた瞬間の様子を
    /// 出す（R02・読み込みの取り消し）/ `state` = 基準・ファイル数・読み込みの状態・全文を読み終えた
    /// ファイル数を出す（読み込みは始めない＝閉じた後の様子をそのまま見る）。対象はアクティブな session の
    /// 変更レビュー（Fleet でも同じ）。
    #[cfg(debug_assertions)]
    pub fn debug_review_probe(
        &mut self,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (name, argument) = command.split_once(':').unwrap_or((command, ""));
        let index = self.project_sessions.active;
        match name {
            "open" => {
                self.open_review_tab(&OpenReview, window, cx);
                return;
            }
            "close" => {
                match self.tabs.iter().position(EditorTab::is_review) {
                    Some(tab) => self.close_tab_at(tab, window, cx),
                    None => eprintln!("REVIEW_PROBE: 変更レビューのタブが無い"),
                }
                // 閉じた瞬間の様子（この後の `state` がこれから動かなければ、読み込みは止まっている）。
                self.debug_print_review_state(index, "closed", cx);
                return;
            }
            "state" => {
                self.debug_print_review_state(index, "state", cx);
                return;
            }
            _ => {}
        }
        let Some(review) = self.activate_review(index, cx) else {
            eprintln!("REVIEW_PROBE: 変更レビューが無い session");
            return;
        };
        // 注記: `select:<path>:<新の行>` / `select-old:<path>:<旧の行>` / `extend(-old):<path>:<行>` /
        // `comment`（入力欄を開く）/ `type:<本文>` / `save` / `tray`（一覧）/ `send`（宛先のメニュー）。
        let line_argument = || {
            let (path, line) = argument.rsplit_once(':')?;
            Some((path.to_string(), line.parse::<u32>().ok()?))
        };
        match name {
            "select" | "select-old" | "extend" | "extend-old" => {
                let Some((path, line)) = line_argument() else {
                    eprintln!("REVIEW_PROBE: {command} は <path>:<行> で");
                    return;
                };
                let side = if name.ends_with("-old") {
                    review_view::NoteSide::Old
                } else {
                    review_view::NoteSide::New
                };
                let found = review.update(cx, |review, cx| {
                    review.select_line(&path, side, line, name.starts_with("extend"), cx)
                });
                if !found {
                    eprintln!("REVIEW_PROBE: 行が見つからない {argument}");
                }
                return;
            }
            "comment" => {
                review.update(cx, |review, cx| review.open_draft(window, cx));
                return;
            }
            "save" => {
                review.update(cx, |review, cx| review.save_draft(window, cx));
                return;
            }
            _ => {}
        }
        review.update(cx, |review, cx| match name {
            "type" => review.set_draft_text(argument, cx),
            "tray" => review.toggle_tray(cx),
            "send" => review.request_send(false, cx),
            "expand" => review.expand_first_fold(cx),
            "menu" => review.toggle_base_menu(cx),
            "head" => review.select_base(project::review::ReviewBase::Head, cx),
            "branch" => review.select_base(
                project::review::ReviewBase::Branch(argument.to_string()),
                cx,
            ),
            "commit" => review.select_base(
                project::review::ReviewBase::Commit(argument.to_string()),
                cx,
            ),
            "ws" => {
                let ignore = !review.ignores_whitespace();
                review.set_ignore_whitespace(ignore, cx);
            }
            "reload" => review.reload(cx),
            other => eprintln!("REVIEW_PROBE: 未知のコマンド {other}"),
        });
    }

    /// 変更レビューの基準・ファイル数・読み込みの状態・全文を読み終えたファイル数を出す（REVIEW_PROBE の
    /// `state` / `close`。読み込みは始めない）。
    #[cfg(debug_assertions)]
    fn debug_print_review_state(&self, index: usize, label: &str, cx: &App) {
        let Some(review) = self
            .project_sessions
            .sessions
            .get(index)
            .and_then(|session| session.review.as_ref())
        else {
            eprintln!("REVIEW_PROBE: 変更レビューが無い session");
            return;
        };
        let review = review.read(cx);
        let (load, highlighted, files) = review.load_progress();
        println!(
            "review({label}): base={:?} oid={:?} files={} load={load} syntax={highlighted}/{files}",
            review.base(),
            review.base_oid(),
            review.file_count()
        );
    }

    /// 開発用: エクスプローラと検索の所作を offscreen で検証する（`NECODER_EXPLORER_PROBE`・
    /// `;` 区切りで順に実行・パスはプロジェクト相対）。
    ///
    /// `expand:<dir>` = フォルダを開く / `scroll:<n>` = ツリーを n 行目へ（仮想化の確認）/
    /// `rename:<path>:<新しい名前>` / `newfile:<dir>:<名前>` / `duplicate:<path>` /
    /// `trash:<path>`（**本物のゴミ箱へ入る**。後に `undo` を続けて戻すこと）/ `undo` = ⌘Z 相当 /
    /// `menu:<path>` = 右クリックメニュー / `blank_menu[:<dir>[:bottom]]` = 余白の右クリックメニュー
    /// （既定ルート・`bottom` で窓の下端の近く）/
    /// `discard:<path>` = 変更の破棄の確認 /
    /// `search:<dir>:<クエリ>` = フォルダ内を検索 / `open:<path>` / `finder` = ⌘P /
    /// `finder_query:<語>` / `finder_confirm` = ⌘P の ⏎。
    #[cfg(debug_assertions)]
    pub fn debug_explorer_probe(
        &mut self,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (name, argument) = command.split_once(':').unwrap_or((command, ""));
        let (argument, value) = argument.split_once(':').unwrap_or((argument, ""));
        let Some(root) = self
            .active_worktree()
            .map(|worktree| worktree.root().to_path_buf())
        else {
            return;
        };
        let target = if argument.is_empty() {
            root.clone()
        } else {
            root.join(argument)
        };
        match name {
            "expand" => {
                let active = self.project_sessions.active;
                if let Some(slot) = self.project_sessions.slot_mut(active) {
                    slot.explorer.expanded.insert(target);
                }
                self.refresh_active_explorer(cx);
            }
            "scroll" => {
                let index = argument.parse::<usize>().unwrap_or(0);
                self.chrome
                    .explorer_scroll
                    .scroll_to_item(index, gpui::ScrollStrategy::Top);
            }
            "rename" | "newfile" => {
                let kind = if name == "rename" {
                    NamingKind::Rename
                } else {
                    NamingKind::NewFile
                };
                self.start_naming(kind, target, name == "newfile", window, cx);
                let value = value.to_string();
                self.explorer.update(cx, |explorer, cx| {
                    explorer.update_naming(|naming| naming.value = value, cx)
                });
                self.confirm_naming(window, cx);
            }
            // 右クリックメニューを行の位置に出す（スクロールしていないツリー前提の見た目確認用）。
            "menu" => {
                let is_dir = target.is_dir();
                let row = self
                    .active_slot()
                    .and_then(|slot| slot.explorer.rows.iter().position(|row| row.path == target))
                    .unwrap_or(0);
                let position = gpui::point(
                    px(RAIL_WIDTH + 140.),
                    px(TITLEBAR_HEIGHT + 28. + (row as f32 + 1.) * ROW_HEIGHT),
                );
                self.show_context_menu(target, is_dir, position, cx);
            }
            // 余白の右クリックメニュー（`blank_menu` = ルート / `blank_menu:<dir>` = そのフォルダ /
            // `blank_menu::bottom` = 窓の下端の近くで押した形＝窓の中へ押し戻す確認）。
            "blank_menu" => {
                let y = if value == "bottom" {
                    window.viewport_size().height - px(60.)
                } else {
                    px(TITLEBAR_HEIGHT + 120.)
                };
                self.show_background_menu(target, gpui::point(px(RAIL_WIDTH + 140.), y), cx);
            }
            "discard" => {
                let status = self
                    .repository
                    .status
                    .get(&target)
                    .copied()
                    .unwrap_or(StatusKind::Modified);
                self.ask_discard(target, status, cx);
            }
            // 確認の「破棄する」を押す（未追跡なら**本物のゴミ箱へ入る**。後に `undo` を続けること）。
            "confirm_discard" => self.confirm_discard(window, cx),
            // フォルダ内を検索（`search:<dir>:<クエリ>`・クエリ省略可）。
            "search" => {
                self.open_folder_search(target, window, cx);
                if let (Some(panel), false) = (self.search_panel.clone(), value.is_empty()) {
                    let query = value.to_string();
                    panel.update(cx, |panel, cx| panel.set_query(query, cx));
                }
            }
            "open" => self.open_file(target, window, cx),
            // ⌘P（`finder` → 列挙を待って `finder_query:<語>` → `finder_confirm` = ⏎）。
            "finder" => self.open_file_finder(&FileFinder, window, cx),
            "finder_query" => self.set_picker_query(argument, cx),
            "finder_confirm" => {
                if let Some(picker) = self.overlays.picker.clone() {
                    picker.update(cx, |picker, cx| picker.confirm_selected(cx));
                }
            }
            "duplicate" => self.duplicate_entry(target, cx),
            "trash" => self.trash_entry(target, window, cx),
            "undo" => {
                self.focus_explorer(window, cx);
                self.undo_file_operation(&UndoFileOperation, window, cx);
            }
            other => eprintln!("EXPLORER_PROBE: 未知のコマンド {other}"),
        }
        cx.notify();
    }

    /// 開発用: Chat モードを offscreen で検証する（`NECODER_CHAT_PROBE`・`;` 区切りで順に実行）。
    ///
    /// `open` = Chat へ / `seed` = 見本の会話と成果物（エージェントを起こさない）/ `history` = 過去の
    /// チャットの行 / `edit:<文字>` = 成果物を書き換える（本番と同じ合図を出す）/ `pick` = 過去のチャットを開く / `send:<文>` = **実エージェントへ送る** / `search:<語>` / `menu` / `delete` /
    /// `remote-device-added:<種類>` = スマホ連携の新しい端末の知らせ / `remote-devices` = そのトーストを押した先 /
    /// `settings:<page>` / `settings-add:<語>` = 設定の「エージェントを追加」/
    /// `settings-connection:<ひな形の id>` = 設定の「接続を追加」/ `settings-open:<id>` = AI
    /// エージェントのページで行を開く / `settings-host:<名前>` = 偽の SSH 先を足して選ぶ /
    /// `settings-theme-save:<名前>` = 外観の「自分のテーマとして保存」を開く / `settings-theme-submit` = その保存を押す / `find:<語>` /
    /// `source` = 右ペインを source 表示へ / `editor` = Chat を抜ける / `peek:<n>` = 右で n 番目の
    /// プロジェクトの Editor のスレッドを開く。
    #[cfg(debug_assertions)]
    pub fn debug_chat_probe(&mut self, command: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (name, argument) = command.split_once(':').unwrap_or((command, ""));
        match name {
            "open" => self.set_chat_mode(true, window, cx),
            "editor" => self.set_chat_mode(false, window, cx),
            // 右で Editor のスレッドを開く（`peek:<プロジェクトの番号>`・既定 0 = 先頭のスレッド）。
            "peek" => {
                self.set_chat_mode(true, window, cx);
                let index = argument.parse::<usize>().unwrap_or(0);
                if let Some(session) = self.project_sessions.sessions.get(index) {
                    let panel = session.agent_panel.clone();
                    self.open_chat_peek(panel, 0, window, cx);
                }
            }
            "seed" => {
                self.set_chat_mode(true, window, cx);
                if let Some(panel) = self.chat_panel() {
                    panel.update(cx, |panel, cx| panel.debug_seed_chat(cx));
                }
            }
            // 一覧の先頭（開いていない過去のチャット）を開く＝再起動後の再開の入口。
            "pick" => {
                self.set_chat_mode(true, window, cx);
                let id = self.chat_panel().and_then(|panel| {
                    panel
                        .read(cx)
                        .chat_rows()
                        .iter()
                        .find(|row| row.activity.is_none() && !row.active)
                        .map(|row| row.id.clone())
                });
                if let (Some(panel), Some(id)) = (self.chat_panel(), id) {
                    panel.update(cx, |panel, cx| panel.open_chat(&id, cx));
                }
            }
            "attach" => {
                let path = PathBuf::from(argument);
                if let Some(panel) = self.chat_panel() {
                    panel.update(cx, |panel, cx| panel.debug_attach(&path, cx));
                }
            }
            "approve" => {
                let kind = argument.to_string();
                if let Some(panel) = self.chat_panel() {
                    panel.update(cx, |panel, cx| panel.debug_answer_permission(&kind, cx));
                }
            }
            "rollback" => {
                let which = argument.to_string();
                if let Some(panel) = self.chat_panel() {
                    panel.update(cx, |panel, cx| panel.debug_restore_checkpoint(&which, cx));
                }
            }
            "paste-image" => {
                self.set_chat_mode(true, window, cx);
                if let Some(panel) = self.chat_panel() {
                    panel.update(cx, |panel, cx| panel.debug_paste_image(window, cx));
                }
            }
            "edit" => {
                let marker = argument.to_string();
                if let Some(panel) = self.chat_panel() {
                    panel.update(cx, |panel, cx| panel.debug_edit_artifact(&marker, cx));
                }
            }
            "history" => {
                if let Some(panel) = self.chat_panel() {
                    panel.update(cx, |panel, cx| panel.debug_seed_chat_history(cx));
                }
            }
            "send" => {
                self.set_chat_mode(true, window, cx);
                if let Some(panel) = self.chat_panel() {
                    let prompt = argument.to_string();
                    panel.update(cx, |panel, cx| panel.send_prompt_text(prompt, cx));
                }
            }
            "search" => {
                let query = argument.to_string();
                self.chrome
                    .chat_search
                    .update(cx, |editor, cx| editor.set_plain_text(&query, cx));
                self.sync_chat_search(cx);
            }
            "menu" => {
                let id = self
                    .chat_panel()
                    .and_then(|panel| panel.read(cx).chat_rows().first().map(|row| row.id.clone()));
                if let Some(id) = id {
                    self.chrome.chat_menu = Some(chat_view::ChatMenuState {
                        id,
                        position: point(px(150.), px(210.)),
                    });
                }
            }
            "delete" => {
                self.chrome.chat_menu = None;
                self.chrome.chat_delete_confirm = self
                    .chat_panel()
                    .and_then(|panel| panel.read(cx).active_chat_id());
            }
            // 設定の「エージェントを追加」を開いて検索語を入れる（H2 の見た目を撮る・空なら全件）。
            "settings-add" => {
                self.set_chat_mode(false, window, cx);
                self.chrome.show_settings = true;
                self.refresh_settings_view(cx);
                let view = self.chrome.settings_view.clone();
                view.update(cx, |view, cx| {
                    view.debug_open_add_agent(argument, window, cx)
                });
            }
            // 設定の「接続を追加」をひな形を選んだ状態で開く（issue #38 H3 の見た目を撮る）。
            "settings-connection" => {
                self.set_chat_mode(false, window, cx);
                self.chrome.show_settings = true;
                self.refresh_settings_view(cx);
                let view = self.chrome.settings_view.clone();
                view.update(cx, |view, cx| {
                    view.debug_open_connection_editor(argument, window, cx)
                });
            }
            // 外観ページで「自分のテーマとして保存」の名前の入力を開く（`settings-theme-save:<名前>`）。
            "settings-theme-save" => {
                self.set_chat_mode(false, window, cx);
                self.chrome.show_settings = true;
                self.refresh_settings_view(cx);
                let view = self.chrome.settings_view.clone();
                view.update(cx, |view, cx| {
                    view.debug_open_theme_save(argument, window, cx)
                });
            }
            // 名前の入力の「保存」を押す（名前が重なる時の理由・保存した後のチップを撮る）。
            "settings-theme-submit" => {
                let view = self.chrome.settings_view.clone();
                view.update(cx, |view, cx| view.debug_submit_theme_save(cx));
            }
            // 設定の「インストール」「ログイン」と同じ経路でコマンドを端末で流す（`settings-run:<コマンド>`）。
            "settings-run" => {
                self.open_command_terminal(
                    argument,
                    &i18n::t!("settings.agent_terminal_setup"),
                    window,
                    cx,
                );
            }
            // AI エージェントのページで「インストール」を押す（`settings-install:codex`・裏で入れてログインへ）。
            "settings-install" => {
                self.set_chat_mode(false, window, cx);
                self.chrome.show_settings = true;
                self.refresh_settings_view(cx);
                let view = self.chrome.settings_view.clone();
                view.update(cx, |view, cx| view.debug_start_agent_setup(argument, cx));
            }
            // AI エージェントのページで「ログイン」を押す（`settings-login:claude`・裏でログイン）。
            "settings-login" => {
                self.set_chat_mode(false, window, cx);
                self.chrome.show_settings = true;
                self.refresh_settings_view(cx);
                let view = self.chrome.settings_view.clone();
                view.update(cx, |view, cx| view.debug_start_agent_login(argument, cx));
            }
            // 初回の案内の手順へ飛ぶ・終える（`onboarding:command` / `onboarding:folder` / `onboarding:finish`）。
            "onboarding" => {
                let view = self.chrome.settings_view.clone();
                view.update(cx, |view, cx| view.debug_onboarding(argument, cx));
            }
            // AI エージェントのページで行を開く（`settings-open:codex`・空なら閉じる）。
            "settings-open" => {
                let view = self.chrome.settings_view.clone();
                view.update(cx, |view, cx| view.debug_expand_agent(argument, cx));
            }
            // AI エージェントのページで偽の SSH 先を足して選ぶ（`settings-host:fake@dev-box`）。一時フォルダの
            // 偽のホームで本物と同じ読み取りのシェルを流す（本物の SSH には繋がない）。
            "settings-host" => {
                let view = self.chrome.settings_view.clone();
                view.update(cx, |view, cx| view.debug_use_fake_host(argument, cx));
            }
            // 設定画面をページ指定で開く（Chat の設定・MCP のコネクタの見た目を撮る）。
            // Remote ホストの「新しい端末が登録された」と同じ IPC の受け口を通す（`<種類>`）。
            "remote-device-added" => {
                let (respond, _receiver) = std::sync::mpsc::channel();
                self.handle_remote_control(
                    "remote_device_added",
                    serde_json::json!({ "model": argument }),
                    respond,
                    cx,
                );
            }
            // そのトーストを押した時と同じ（設定 › スマホ連携 を開く）。
            "remote-devices" => {
                self.set_chat_mode(false, window, cx);
                self.open_remote_devices(cx);
            }
            "settings" => {
                self.set_chat_mode(false, window, cx);
                self.chrome.show_settings = true;
                // ⌘, と同じ読み直し（Skills 節の一覧にアクティブなプロジェクトを含める）。
                self.refresh_settings_view(cx);
                let view = self.chrome.settings_view.clone();
                view.update(cx, |view, cx| view.debug_select_page(argument, cx));
            }
            // コネクタの詳細を開く（一覧を確かめ終わってから。引数はサービス名 `claude.ai Gmail`）。
            "connector" => {
                let view = self.chrome.settings_view.clone();
                view.update(cx, |view, cx| view.debug_open_connector(argument, cx));
            }
            // transcript 内の検索（⌘F）。
            "find" => {
                self.set_chat_mode(true, window, cx);
                if let Some(panel) = self.chat_panel() {
                    let query = argument.to_string();
                    panel.update(cx, |panel, cx| {
                        panel.debug_find_in_transcript(&query, window, cx)
                    });
                }
            }
            "source" => {
                if let Some(editor) = self.active_editor() {
                    editor.update(cx, |editor, cx| editor.set_rendered_html(false, cx));
                }
            }
            "state" => {
                let rows = self
                    .chat_panel()
                    .map(|panel| panel.read(cx).chat_rows().len())
                    .unwrap_or(0);
                let dir = self
                    .chat_panel()
                    .and_then(|panel| panel.read(cx).active_chat_dir());
                println!(
                    "chat: mode={} rows={rows} tabs={} dir={dir:?}",
                    self.chat_mode(),
                    self.tabs.len()
                );
            }
            other => eprintln!("CHAT_PROBE: 未知のコマンド {other}"),
        }
        cx.notify();
    }

    /// 開発用: AI 全画面（⌘⇧⏎）を駆動する。
    #[cfg(debug_assertions)]
    pub fn debug_agent_full_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_agent_full_screen(&ToggleAgentFullScreen, window, cx);
    }

    /// 開発用: SSH 入力バーを開く（M13 の描画検証）。
    #[cfg(debug_assertions)]
    pub fn debug_open_ssh_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_ssh_input(window, cx);
    }

    /// 開発用: askpass 入力欄を開く（NECODER_ASKPASS_PROBE の描画検証）。
    /// 応答先は捨てるので、Enter / Escape どちらでも送り先は消えているだけ。
    #[cfg(all(debug_assertions, unix))]
    /// `attempt` は 1 = 初回・2 以上 = 再入力の表示（`NECODER_ASKPASS_PROBE` の値をそのまま渡す）。
    /// `host_key` なら初めてのホストの確認（`NECODER_ASKPASS_PROBE=hostkey`・原文は OpenSSH 10 の形）。
    pub fn debug_open_askpass(&mut self, attempt: u32, host_key: bool, cx: &mut Context<Self>) {
        let (respond, _discard) = std::sync::mpsc::channel();
        let prompt = if host_key {
            "The authenticity of host 'devbox.example.internal (192.0.2.10)' can't be established.\n\
             ED25519 key fingerprint is: SHA256:uPOpbkbSOY8NyQTEh1ze1i8GO/9bEaYjc6adu7q7k28\n\
             This key is not known by any other names.\n\
             Are you sure you want to continue connecting (yes/no/[fingerprint])? "
        } else {
            "user@example.internal's password:"
        };
        self.open_askpass(prompt.to_string(), attempt, respond, cx);
    }

    /// 開発用: SSH ホストピッカーを開く（NECODER_SSH_HOST_PROBE の描画検証・M13）。
    #[cfg(debug_assertions)]
    pub fn debug_open_ssh_host_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_ssh_host_picker(&RemoteSsh, window, cx);
    }

    /// 開発用: ターミナルを開いて file:line リンクのクリック相当イベントを発火（M13 の結線検証）。
    #[cfg(debug_assertions)]
    pub fn debug_terminal_link(
        &mut self,
        path: String,
        line: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_terminal(&ToggleTerminal, window, cx);
        self.terminal_dock
            .update(cx, |dock, cx| dock.emit_open_path(path, line, cx));
    }

    /// 開発用: 下ドックの端末を offscreen で駆動する（`NECODER_TERMINAL_PROBE`・`;` 区切り）。
    /// `open` = 下ドックの端末を開いてフォーカス。それ以外は端末へ渡す
    /// （[`terminal_view::TerminalView::debug_probe`]: `type:` / `select:` / `find:` など）。
    #[cfg(debug_assertions)]
    pub fn debug_terminal_probe(
        &mut self,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (name, argument) = command.split_once(':').unwrap_or((command, ""));
        if name == "open" {
            self.chrome.show_bottom = true;
            self.focus_active_terminal(window, cx);
        } else if name == "shells" {
            // シェルのピッカー（設定 › ターミナル の「選択…」と同じ・Windows の一覧を撮る）。
            self.open_shell_picker(window, cx);
        } else if name == "shell-menu" {
            // ターミナルの「▾」（シェルを選んで新しく開く）。
            let dock = self.terminal_dock.clone();
            self.open_new_terminal_shell_picker(dock, window, cx);
        } else {
            let terminal = self
                .terminal_dock
                .update(cx, |dock, cx| dock.ensure_active(cx));
            terminal.update(cx, |terminal, cx| {
                terminal.debug_probe(name, argument, window, cx)
            });
        }
        cx.notify();
    }

    /// 開発用: レールの「＋」ランチャー（最近使った項目を開く…）を開く。`query` があれば入力欄に入れて
    /// 絞り込む（`NECODER_LAUNCHER_PROBE`・入力欄と絞り込みの offscreen 検証）。
    #[cfg(debug_assertions)]
    pub fn debug_open_launcher(
        &mut self,
        query: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_launcher(window, cx);
        if let Some(query) = query {
            self.set_picker_query(query, cx);
        }
    }

    /// 開発用: ⌘O スイッチャーを開く（M12-12 のオフスクリーン検証）。`query` があれば開いてから
    /// 絞り込む（選んだ行の行き先がレールで光るのを撮る）。
    #[cfg(debug_assertions)]
    pub fn debug_open_switcher(
        &mut self,
        query: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_project_switcher(&ProjectSwitcher, window, cx);
        if let Some(query) = query {
            self.set_picker_query(query, cx);
        }
    }

    /// 開発用: ⌘P ファイルファインダを開く（`NECODER_FINDER_PROBE`・空プロジェクトの
    /// 作成アクション検証）。`confirm` = 列挙が終わって picker が開いた頃（700ms 後）に
    /// 先頭候補を確定する（空プロジェクトなら「新規ファイル…」→ 命名行が出るところまで通す）。
    #[cfg(debug_assertions)]
    pub fn debug_file_finder_probe(
        &mut self,
        confirm: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_file_finder(&FileFinder, window, cx);
        if !confirm {
            return;
        }
        let Some(handle) = window.window_handle().downcast::<Workspace>() else {
            return;
        };
        cx.spawn(async move |_workspace, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(700))
                .await;
            let _ = handle.update(cx, |workspace, _window, cx| {
                if let Some(picker) = workspace.overlays.picker.clone() {
                    picker.update(cx, |picker, cx| picker.confirm_selected(cx));
                }
            });
        })
        .detach();
    }

    /// 開発用: エクスプローラ D&D の落着処理を直接叩く（`NECODER_DROP_PROBE`）。
    /// `"move:<src>:<dir>"` = 内部移動・`"copy:<絶対src>:<dir>"` = Finder からのコピー。
    /// src/dir はプロジェクト相対（copy の src は絶対）・dir 空 = ルート。
    /// ドラッグのジェスチャ（drag_over ハイライト）自体は実マウスでしか出ないので実機で見る。
    #[cfg(debug_assertions)]
    pub fn debug_drop_probe(&mut self, spec: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self
            .active_worktree()
            .map(|worktree| worktree.root().to_path_buf())
        else {
            return;
        };
        let dir_of = |dir: &str| {
            if dir.is_empty() {
                root.clone()
            } else {
                root.join(dir)
            }
        };
        let parts: Vec<&str> = spec.splitn(3, ':').collect();
        match parts[..] {
            ["move", source, dir] => {
                self.move_entry_by_drop(root.join(source), dir_of(dir), window, cx)
            }
            ["copy", source, dir] => {
                self.copy_external_paths_by_drop(&[PathBuf::from(source)], dir_of(dir), cx)
            }
            _ => eprintln!("NECODER_DROP_PROBE が不正: {spec:?}"),
        }
    }

    /// 開発用: ⌘⇧P を開き、query で絞り込む（M13 のオフスクリーン検証）。
    /// `confirm` なら先頭候補を確定 = 実際にアクションが dispatch されるところまで通す。
    #[cfg(debug_assertions)]
    pub fn debug_palette_probe(
        &mut self,
        query: String,
        confirm: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_command_palette(&CommandPalette, window, cx);
        let Some(picker) = self.overlays.picker.clone() else {
            return;
        };
        if !query.is_empty() {
            self.set_picker_query(&query, cx);
        }
        if confirm {
            picker.update(cx, |picker, cx| picker.confirm_selected(cx));
        }
    }

    /// 開発用: Todo ボードを開く（M12-10 のオフスクリーン検証）。
    /// `NECODER_TODOS_PLAN=1` なら ✨今日の計画も発火、`NECODER_TODOS_SEND=<line>` なら
    /// その行を ▶ で AI へ送る（受入「チェックがひとりでに入る」の自動 round trip）。
    #[cfg(debug_assertions)]
    pub fn debug_open_todo_board(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.todo_panel.read(cx).open {
            self.toggle_todo_board(&ToggleTodoBoard, window, cx);
        }
        // `NECODER_TODOS_ADD=<文>` なら ＋ と同じ入口で追加欄を開き、文を入れる（issue #29 の描画検証）。
        if let Ok(text) = std::env::var("NECODER_TODOS_ADD") {
            self.todo_panel.update(cx, |panel, cx| {
                panel.start_add(window, cx);
                if let Some(editor) = panel.add_input.clone() {
                    editor.update(cx, |editor, cx| editor.set_plain_text(&text, cx));
                }
            });
        }
        if std::env::var("NECODER_TODOS_PLAN").is_ok_and(|value| value == "1") {
            self.run_daily_plan_for(self.project_sessions.active, cx);
        }
        if let Ok(line) = std::env::var("NECODER_TODOS_SEND") {
            if let Ok(line) = line.parse::<usize>() {
                // 板の読み込み（bg）完了を待ってから該当行を送る。
                let Some(handle) = window.window_handle().downcast::<Workspace>() else {
                    return;
                };
                cx.spawn(async move |_workspace, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1500))
                        .await;
                    let _ = handle.update(cx, |workspace, _window, cx| {
                        let text = workspace
                            .todo_panel
                            .read(cx)
                            .items
                            .iter()
                            .find(|item| item.line == line)
                            .map(|item| item.text.clone());
                        match text {
                            Some(text) => {
                                eprintln!("TODOS_PROBE: ▶ 送信 line={line} text={text}");
                                workspace.send_todo_to_agent_for(
                                    workspace.project_sessions.active,
                                    line,
                                    text,
                                    cx,
                                );
                            }
                            None => eprintln!("TODOS_PROBE: line={line} が見つからない"),
                        }
                    });
                })
                .detach();
            }
        }
    }

    /// 開発用: 全選択 → ⌘I → 指示を流し込んで実行（M12-8 のオフスクリーン検証）。
    /// `accept` なら提案到着をポーリングして適用 + 保存まで行う（受入の自動 round trip）。
    #[cfg(debug_assertions)]
    pub fn debug_inline_probe(
        &mut self,
        instruction: String,
        accept: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.active_editor() else {
            return;
        };
        editor.update(cx, |view, cx| {
            let end = view.buffer().len_bytes();
            view.select_byte_range(0..end, cx);
        });
        self.open_inline_edit(&InlineEdit, window, cx);
        let Some(state) = self.inline_edit.as_mut() else {
            eprintln!("INLINE_PROBE: 開けなかった（エディタ無し/対象空）");
            return;
        };
        state.instruction = instruction;
        self.execute_inline_edit(window, cx);
        if !accept {
            return;
        }
        let Some(handle) = window.window_handle().downcast::<Workspace>() else {
            return;
        };
        cx.spawn(async move |_workspace, cx| {
            // 500ms 間隔で最大 120s（claude -p は数秒〜十数秒かかる）。
            for _ in 0..240 {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(500))
                    .await;
                let done = handle
                    .update(cx, |workspace, window, cx| {
                        let Some(state) = workspace.inline_edit.as_ref() else {
                            return true; // 閉じられた
                        };
                        if let Some(error) = &state.error {
                            eprintln!("INLINE_PROBE: 失敗 {error}");
                            return true;
                        }
                        if state.proposal.is_some() {
                            workspace.accept_inline_edit(window, cx);
                            workspace.save_active(&SaveActive, window, cx);
                            eprintln!("INLINE_PROBE: 適用+保存した");
                            return true;
                        }
                        false
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    /// 開発用: アクティブファイルの diff タブを開く（オフスクリーン検証）。
    #[cfg(debug_assertions)]
    pub fn debug_open_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_diff_tab(&OpenDiff, window, cx);
    }

    /// 開発用: ⌘⇧O アウトラインを開く（オフスクリーン検証）。
    #[cfg(debug_assertions)]
    pub fn debug_outline_probe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_outline(&OutlineSymbols, window, cx);
    }

    /// 開発用: ⌥⇧F 相当のフォーマット→保存を実行する（オフスクリーン検証）。
    #[cfg(debug_assertions)]
    pub fn debug_format_probe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_format(true, window, cx);
    }

    /// 開発用: アクティブエディタが .md なら整形プレビュー（rendered）へ切り替える（⌘⇧V 相当）。
    #[cfg(debug_assertions)]
    pub fn debug_markdown_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.active_editor() {
            editor.update(cx, |editor, cx| editor.set_rendered_markdown(true, cx));
        }
    }

    /// 開発用: アクティブなローカル .html を OS 標準 WebView プレビューへ切り替える。
    #[cfg(debug_assertions)]
    pub fn debug_html_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.active_editor() {
            editor.update(cx, |editor, cx| editor.set_rendered_html(true, cx));
        }
    }

    /// 開発用: アクティブ .html の source ⇄ preview をトグルする（WebView 自動破棄の offscreen 検証）。
    #[cfg(debug_assertions)]
    pub fn debug_html_preview_toggle(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.active_editor() {
            editor.update(cx, |editor, cx| {
                let on = !editor.rendered_html();
                editor.set_rendered_html(on, cx);
            });
        }
    }

    /// 開発用: 復元バーの「復元」を押す（オフスクリーン検証。pending が無ければ何もしない）。
    #[cfg(debug_assertions)]
    pub fn debug_restore_hot_exit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.hot_exit_pending.is_some() {
            if std::env::var_os("NECODER_HOTEXIT_DEBUG").is_some() {
                eprintln!("hotexit: 自動復元を実行");
            }
            self.restore_hot_exit(window, cx);
        }
    }

    /// 開発用: (row, col) にキャレットを置いて ⌘K ⌘I 相当の hover を出す（オフスクリーン検証）。
    /// キャレット矩形は直近 paint 由来なので、移動後 1 拍おいてから hover を出す。
    #[cfg(debug_assertions)]
    pub fn debug_hover_probe(
        &mut self,
        row: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.active_editor() else {
            return;
        };
        editor.update(cx, |view, cx| view.reveal_position(row, column, cx));
        let Some(handle) = window.window_handle().downcast::<Workspace>() else {
            return;
        };
        cx.spawn(async move |_workspace, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(300))
                .await;
            let _ = handle.update(cx, |workspace, window, cx| {
                workspace.show_hover_at_caret(&ShowHover, window, cx);
            });
        })
        .detach();
    }

    /// 開発用: レール関連フローを実コードで駆動しオフスクリーン検証する（M10-2）。
    /// `open-branch:<name>` = ブランチを worktree としてレールに開く（新窓でなくレール）。
    /// `remove-active` = アクティブスロットをレールから外す（隣へビュー張り替えの確認）。
    #[cfg(debug_assertions)]
    pub fn debug_rail_probe(&mut self, command: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(branch) = command.strip_prefix("open-branch:") {
            self.open_branch_worktree(branch.to_string(), cx);
        } else if command == "remove-active" {
            self.remove_project_slot(self.project_sessions.active, window, cx);
        }
    }

    /// 開発用: ⌘F バーをクエリ入りで開く（オフスクリーン検証）。`replace` があれば置換行も開く。
    #[cfg(debug_assertions)]
    pub fn debug_open_buffer_search(
        &mut self,
        query: String,
        replace: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_buffer_search_impl(replace.is_some(), window, cx);
        if let Some(state) = self.buffer_search.as_ref() {
            let (query_input, replace_input) =
                (state.query_input.clone(), state.replace_input.clone());
            query_input.update(cx, |input, cx| input.set_plain_text(&query, cx));
            if let Some(replace) = replace {
                replace_input.update(cx, |input, cx| input.set_plain_text(&replace, cx));
            }
        }
        self.on_buffer_search_input_changed(cx);
        self.refresh_buffer_search(true, cx);
    }
}
