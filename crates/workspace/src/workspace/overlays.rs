// 出典: ⌘P の「最近開いたファイルを上に・無視されたファイルは 2 回目に」（D19）は、
// stablyai/orca@646e9a5 の `docs/site/content/docs/model/quick-open.mdx` と
// `src/shared/quick-open-filter.ts`（ignoredPass）の考え方を参考にした（実装は独立）。
use crate::workspace::*;

impl Workspace {
    pub(crate) fn open_file_finder(
        &mut self,
        _: &FileFinder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(worktree) = self.active_worktree() else {
            return;
        };
        let Some(handle) = window.window_handle().downcast::<Workspace>() else {
            return;
        };
        let worktree_for_list = worktree.clone();
        let files_task = cx.background_executor().spawn({
            let host = worktree_for_list.host().clone();
            let root = worktree_for_list.root().to_path_buf();
            // 50k: 実測で refilter ~10ms/キー = 1 フレーム内（examples/bench_fuzzy・
            // terminal-stack-2026 §4 の「fzf+rg に負けない」ライン）。列挙は背景なので開く速さに影響しない。
            async move { project::all_files_on(host.as_ref(), &root, 50_000) }
        });
        cx.spawn(async move |_workspace, cx| {
            let files = files_task.await;
            let _ = handle.update(cx, |workspace, window, cx| {
                // 最近開いたファイルを上へ（D19）。新しい順の添字 → 加点。
                let recent: HashMap<&Path, usize> = workspace
                    .active_slot()
                    .map(|slot| {
                        slot.explorer
                            .recent_files()
                            .iter()
                            .enumerate()
                            .map(|(rank, path)| (path.as_path(), rank))
                            .collect()
                    })
                    .unwrap_or_default();
                let mut items: Vec<PickerItem> = files
                    .iter()
                    .enumerate()
                    .map(|(id, (path, relative))| {
                        let boost = recent
                            .get(path.as_path())
                            .map_or(0, |rank| finder_recent_boost(*rank));
                        PickerItem::new(id, relative.clone()).with_boost(boost)
                    })
                    .collect();
                // 空プロジェクト（列挙 0 件）では作成アクションを出す — 「⌘P で何も出来ない」を
                // 避ける。ファイル操作は local のみ（M10・エクスプローラの右クリックと同じ制約）。
                let is_local = workspace
                    .active_worktree()
                    .map(|worktree| !worktree.is_remote())
                    .unwrap_or(false);
                if items.is_empty() && is_local {
                    items.push(PickerItem::new(
                        FINDER_ACTION_NEW_FILE,
                        i18n::t!("finder.new_file"),
                    ));
                    items.push(PickerItem::new(
                        FINDER_ACTION_NEW_DIR,
                        i18n::t!("finder.new_dir"),
                    ));
                }
                workspace.overlays.picker_files = files.into_iter().map(|(path, _)| path).collect();
                workspace.open_picker(
                    PickerMode::Files,
                    i18n::t!("finder.files"),
                    items,
                    window,
                    cx,
                );
                // 1 回目で見つからない時だけ「無視されたファイルも探す」を出す（2 回目・local のみ）。
                if is_local {
                    if let Some(picker) = workspace.overlays.picker.clone() {
                        picker.update(cx, |picker, cx| {
                            picker.set_fallback_action(
                                Some((
                                    FINDER_ACTION_SEARCH_IGNORED,
                                    SharedString::from(i18n::t!("finder.search_ignored")),
                                )),
                                cx,
                            )
                        });
                    }
                }
            });
        })
        .detach();
    }

    /// ⌘P の 2 回目（D19）: gitignore で隠れたファイルを背景で集め、今の Picker の後ろに足す
    /// （加点はマイナス＝1 回目の一致より必ず下）。Picker は開いたまま・クエリもそのまま。
    fn search_ignored_files(&mut self, cx: &mut Context<Self>) {
        let Some(picker) = self.overlays.picker.clone() else {
            return;
        };
        let Some(root) = self
            .active_worktree()
            .filter(|worktree| !worktree.is_remote())
            .map(|worktree| worktree.root().to_path_buf())
        else {
            return;
        };
        let listed: std::collections::HashSet<PathBuf> =
            self.overlays.picker_files.iter().cloned().collect();
        picker.update(cx, |picker, cx| {
            picker.set_fallback_action(
                Some((
                    FINDER_ACTION_IGNORED_EMPTY,
                    SharedString::from(i18n::t!("finder.searching_ignored")),
                )),
                cx,
            )
        });
        cx.spawn(async move |workspace, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { project::ignored_files_local(&root, &listed, 50_000) })
                .await;
            let updated = workspace.update(cx, |workspace, cx| {
                // 待つ間に閉じた・別の Picker を開いた場合は捨てる。
                if workspace.overlays.picker.as_ref() != Some(&picker)
                    || workspace.overlays.picker_mode != PickerMode::Files
                {
                    return;
                }
                let start = workspace.overlays.picker_files.len();
                let detail = SharedString::from(i18n::t!("finder.ignored_detail"));
                let items = found
                    .iter()
                    .enumerate()
                    .map(|(offset, (_, relative))| {
                        PickerItem::new(start + offset, relative.clone())
                            .with_detail(detail.clone())
                            .with_boost(FINDER_IGNORED_BOOST)
                    })
                    .collect();
                workspace
                    .overlays
                    .picker_files
                    .extend(found.into_iter().map(|(path, _)| path));
                picker.update(cx, |picker, cx| {
                    picker.append_items(items, cx);
                    picker.set_fallback_action(
                        Some((
                            FINDER_ACTION_IGNORED_EMPTY,
                            SharedString::from(i18n::t!("finder.ignored_not_found")),
                        )),
                        cx,
                    );
                });
            });
            if let Err(error) = updated {
                eprintln!("無視されたファイルの一覧を反映できない: {error:#}");
            }
        })
        .detach();
    }

    /// ⌘⇧P コマンドパレット（M13）: [`CommandRegistry`] を名前+キー併記で並べ、
    /// 確定でアクションを dispatch する（閉じてから = エディタ/Workspace コンテキストで解決）。
    pub(crate) fn open_command_palette(
        &mut self,
        _: &CommandPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sections = keymap_core::parse(&keymap_core::default_keymap_json(
            keymap_core::KeymapPlatform::current(),
        ))
        .unwrap_or_default();
        let mut items: Vec<PickerItem> = COMMAND_REGISTRY
            .entries()
            .iter()
            .enumerate()
            // 使わないエージェント（O16）の「新しいスレッド（…）」は出さない。
            .filter(|(_, entry)| {
                editor_area::agent_for_thread_action(entry.action_name)
                    .is_none_or(|agent| settings::agent_label_enabled(cx, agent))
            })
            .map(|(id, entry)| {
                let mut item = PickerItem::new(id, i18n::t!(entry.label_key));
                if let Some(keystrokes) = keymap_core::key_for_action(&sections, entry.action_name)
                {
                    item = item.with_detail(keymap_core::pretty_keystroke_for(
                        keymap_core::KeymapPlatform::current(),
                        &keystrokes,
                    ));
                }
                item
            })
            .collect();
        // 設定で足したエージェント（H1）の「新しいスレッド（…）」。action を持たないので行の id で引く。
        self.overlays.picker_agent_threads = settings::agent_catalog(cx)
            .customs()
            .iter()
            .map(|custom| SharedString::from(custom.label.clone()))
            .filter(|label| settings::agent_label_enabled(cx, label))
            .collect();
        items.extend(self.overlays.picker_agent_threads.iter().enumerate().map(
            |(position, label)| {
                PickerItem::new(
                    PALETTE_CUSTOM_AGENT_ROW + position,
                    i18n::t!("cmd.new_thread_with", "agent" => label.as_ref()),
                )
            },
        ));
        self.open_picker(
            PickerMode::Commands,
            i18n::t!("palette.placeholder"),
            items,
            window,
            cx,
        );
    }

    /// ⌘O スイッチャー（2 階層・M12-12）: プロジェクト行 + 配下の branch/worktree 行を
    /// 1 リストに並べる（UI-SPEC §7）。まずプロジェクト行だけで即開き、worktree 一覧と
    /// ahead/behind/dirty は背景で集めて後から差し込む（開く速さを守る）。
    pub(crate) fn open_project_switcher(
        &mut self,
        _: &ProjectSwitcher,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.picker_worktree_rows = Vec::new();
        let items = self.build_switcher_items(&[], cx).0;
        self.open_picker(
            PickerMode::Projects,
            i18n::t!("finder.projects"),
            items,
            window,
            cx,
        );
        // 背景収集: 各プロジェクトの worktree 一覧 + それぞれの status（git 2 コマンド/worktree）。
        let sources: Vec<(usize, Arc<dyn Host>, PathBuf)> = self
            .project_sessions
            .projects
            .iter()
            .enumerate()
            .map(|(index, slot)| {
                (
                    index,
                    slot.worktree.host().clone(),
                    slot.worktree.root().to_path_buf(),
                )
            })
            .collect();
        cx.spawn(async move |workspace, cx| {
            let collected = cx
                .background_executor()
                .spawn(async move {
                    sources
                        .into_iter()
                        .map(|(index, host, root)| {
                            let rows: Vec<(project::GitWorktree, project::WorktreeStatus)> =
                                project::git_worktrees_on(host.as_ref(), &root)
                                    .into_iter()
                                    .map(|worktree| {
                                        let status = project::worktree_status_on(
                                            host.as_ref(),
                                            &worktree.path,
                                        )
                                        .unwrap_or_default();
                                        (worktree, status)
                                    })
                                    .collect();
                            (index, rows)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = workspace.update(cx, |workspace, cx| {
                // ⌘O がまだ Projects モードで開いている時だけ差し込む。
                if workspace.overlays.picker_mode != PickerMode::Projects {
                    return;
                }
                let Some(picker) = workspace.overlays.picker.clone() else {
                    return;
                };
                let (items, rows) = workspace.build_switcher_items(&collected, cx);
                workspace.picker_worktree_rows = rows;
                picker.update(cx, |picker, cx| picker.set_items(items, cx));
            });
        })
        .detach();
    }

    /// ⌘O の行を組む: プロジェクト行（●色 + 名前 + パス + 実行中ドット）+ 配下の
    /// worktree 行（⎇ branch + ↑↓/dirty + 実行中ドット）。戻りは
    /// (items, id-1000 → (path, 並ぶプロジェクトの枠) 表)。
    pub(crate) fn build_switcher_items(
        &self,
        collected: &[(usize, Vec<(project::GitWorktree, project::WorktreeStatus)>)],
        cx: &App,
    ) -> (Vec<PickerItem>, Vec<(PathBuf, usize)>) {
        let registry = cx.try_global::<agent_panel::RunningRegistry>();
        // ambient に出す状態（実行中/承認待ち/完了・未確認）のスレッド色をドットに。Idle は出さない。
        let running_dots = |path: &Path| -> Vec<Hsla> {
            registry
                .and_then(|registry| registry.0.get(path))
                .map(|rows| {
                    rows.iter()
                        .filter(|(_, _, activity)| activity.is_signal())
                        .map(|(_, color, _)| *color)
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut items = Vec::new();
        let mut rows: Vec<(PathBuf, usize)> = Vec::new();
        for (index, slot) in self.project_sessions.projects.iter().enumerate() {
            let root = slot.worktree.root();
            items.push(
                PickerItem::new(index, slot.name.clone())
                    .with_detail(root.display().to_string())
                    .with_accent(slot.color)
                    .with_dots(running_dots(root)),
            );
            let Some((_, worktrees)) = collected.iter().find(|(i, _)| *i == index) else {
                continue;
            };
            for (worktree, status) in worktrees {
                let branch = worktree
                    .branch
                    .clone()
                    .unwrap_or_else(|| "(detached)".to_string());
                let mut meta = String::new();
                if worktree.path == root {
                    meta.push_str("✓ ");
                }
                if status.ahead > 0 {
                    meta.push_str(&format!("↑{} ", status.ahead));
                }
                if status.behind > 0 {
                    meta.push_str(&format!("↓{} ", status.behind));
                }
                if status.dirty {
                    meta.push('●');
                }
                let name = worktree
                    .path
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_default();
                let detail = format!("{name}  {}", meta.trim_end())
                    .trim_end()
                    .to_string();
                items.push(
                    PickerItem::new(1000 + rows.len(), format!("    ⎇ {branch}"))
                        .with_detail(detail)
                        .with_dots(running_dots(&worktree.path)),
                );
                rows.push((worktree.path.clone(), index));
            }
        }
        (items, rows)
    }

    /// ⌘O で選んでいる行の行き先の枠（開いている間だけ）。worktree の行は、その worktree が
    /// 枠として開いていればその枠、無ければその行が並ぶプロジェクトの枠（確定した時の行き先と
    /// 同じ見方・`open_worktree_target`）。
    fn switcher_selected_slot(&self, cx: &App) -> Option<usize> {
        if self.overlays.picker_mode != PickerMode::Projects {
            return None;
        }
        let id = self.overlays.picker.as_ref()?.read(cx).selected_id()?;
        let projects = &self.project_sessions.projects;
        if id < 1000 {
            return (id < projects.len()).then_some(id);
        }
        let (path, parent) = self.picker_worktree_rows.get(id - 1000)?;
        projects
            .iter()
            .position(|slot| slot.worktree.root() == path.as_path())
            .or(Some(*parent))
    }

    /// ⌘O で選んでいる行の行き先を、レールのどの枠で光らせるか（本人要望・2026-10-01）。
    /// 名前で選んだプロジェクトがレールのどこに居るかを、その場で目で結べるようにする。
    /// レールに載るのは統合先の枠だけなので、Task の行き先は同じリポジトリの統合先の枠
    /// （今いる枠の点け方と同じ・`render_rail`）。⌘O が閉じていれば空。
    pub(crate) fn switcher_rail_slots(&self, cx: &App) -> Vec<usize> {
        let projects = &self.project_sessions.projects;
        let Some((target, slot)) = self
            .switcher_selected_slot(cx)
            .and_then(|index| projects.get(index).map(|slot| (index, slot)))
        else {
            return Vec::new();
        };
        if slot.task_space.is_integration() {
            return vec![target];
        }
        let repository = slot.task_space.repository_id.as_str();
        if repository.is_empty() {
            return Vec::new();
        }
        projects
            .iter()
            .enumerate()
            .filter(|(_, other)| {
                other.task_space.is_integration() && other.task_space.repository_id == repository
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// ⌘O の worktree 行を確定: 現プロジェクトなら何もしない・レールに居れば切替・
    /// 居なければ**このウィンドウのレールに開く**（M10-2 でウィンドウモデルを更新。新窓は右クリック明示）。
    pub(crate) fn open_worktree_target(
        &mut self,
        path: PathBuf,
        branch: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(index) = self
            .project_sessions
            .projects
            .iter()
            .position(|slot| slot.worktree.root() == path.as_path())
        {
            self.switch_project(index, window, cx);
            return;
        }
        let host = match self.active_worktree() {
            Some(worktree) => worktree.host().clone(),
            None => host::LocalHost::shared(),
        };
        self.open_folder_in_rail(host, path, branch, cx);
    }

    // ── 「＋」統一オープン（開く系アクション + 最近・local/remote 混在） ──

    /// レール `＋` の統一 launcher。フォルダ/ファイル/リモートの固定操作 + 最近（local + remote を
    /// opened_at 降順でマージ）を ⌘O と同じ広い `.palette` に 1 枚で出す。最近行は●識別色 +
    /// 実行中スレッドのドットを付ける（色による方向感覚）。⏎ = 現レールに開く。id は `picker_open_rows` の添字。
    /// メニュー「最近使った項目を開く…」/ パレット。ランチャー（最近 + 開く導線）を開く。
    /// Enter = レールに追加して切替 / ⌘⏎ = 新しいウィンドウ（VSCode の Open Recent 互換）。
    pub(crate) fn open_recent_action(
        &mut self,
        _: &OpenRecent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_launcher(window, cx);
    }

    /// メニュー「開く…」。ネイティブのフォルダ選択ダイアログ → レールに追加。
    pub(crate) fn open_dialog_action(
        &mut self,
        _: &OpenDialog,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_project_via_dialog(cx);
    }

    pub(crate) fn open_launcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut rows: Vec<OpenRow> = vec![
            OpenRow::OpenFolder,
            OpenRow::OpenFile,
            OpenRow::ConnectRemote,
        ];
        let mut items = vec![
            PickerItem::new(0, i18n::t!("launcher.open_folder")),
            PickerItem::new(1, i18n::t!("launcher.open_file")),
            PickerItem::new(2, i18n::t!("launcher.connect_remote")),
        ];

        // 最近（local + remote を opened_at 降順でマージ・上位 LAUNCHER_RECENT_LIMIT）。
        enum Recent {
            Local {
                path: PathBuf,
                name: String,
                at: i64,
            },
            Remote {
                host: String,
                path: String,
                name: String,
                at: i64,
            },
        }
        let mut recents: Vec<Recent> = Vec::new();
        if let Some(storage) = self.persistence.storage.as_ref() {
            for (path, name, at) in storage.recent_local_projects().unwrap_or_default() {
                recents.push(Recent::Local {
                    path: PathBuf::from(path),
                    name,
                    at,
                });
            }
            for (host, path, name, at) in storage.recent_remote_projects().unwrap_or_default() {
                recents.push(Recent::Remote {
                    host,
                    path,
                    name,
                    at,
                });
            }
        }
        let opened_at = |recent: &Recent| match recent {
            Recent::Local { at, .. } => *at,
            Recent::Remote { at, .. } => *at,
        };
        recents.sort_by(|a, b| opened_at(b).cmp(&opened_at(a)));
        recents.truncate(LAUNCHER_RECENT_LIMIT);

        let registry = cx.try_global::<agent_panel::RunningRegistry>();
        let running_dots = |root: &Path| -> Vec<Hsla> {
            registry
                .and_then(|registry| registry.0.get(root))
                .map(|threads| {
                    threads
                        .iter()
                        .filter(|(_, _, activity)| activity.is_signal())
                        .map(|(_, color, _)| *color)
                        .collect()
                })
                .unwrap_or_default()
        };

        for recent in recents {
            let id = rows.len();
            match recent {
                Recent::Local { path, name, .. } => {
                    let accent = self.recent_accent(Some(&path), &path.to_string_lossy());
                    let dots = running_dots(&path);
                    items.push(
                        PickerItem::new(id, name)
                            .with_detail(path.display().to_string())
                            .with_match_detail()
                            .with_accent(accent)
                            .with_dots(dots),
                    );
                    rows.push(OpenRow::RecentLocal(path));
                }
                Recent::Remote {
                    host, path, name, ..
                } => {
                    let uri = format!("ssh://{host}{path}");
                    let accent = self.recent_accent(None, &uri);
                    items.push(
                        PickerItem::new(id, name)
                            .with_detail(format!("{host}:{path}"))
                            .with_match_detail()
                            .with_accent(accent),
                    );
                    rows.push(OpenRow::RecentRemote(uri));
                }
            }
        }

        self.picker_open_rows = rows;
        self.open_picker(
            PickerMode::OpenLauncher,
            i18n::t!("launcher.placeholder"),
            items,
            window,
            cx,
        );
    }

    /// 「最近」行の●色。レールで開いていればその slot 色（方向感覚の連続）、無ければキー
    /// （path/uri）から安定なパレット色を焼き付ける（開き直しても不変・disk を読まない）。
    fn recent_accent(&self, open_root: Option<&Path>, key: &str) -> Hsla {
        if let Some(root) = open_root {
            if let Some(slot) = self
                .project_sessions
                .projects
                .iter()
                .find(|slot| slot.worktree.root() == root)
            {
                return slot.color;
            }
        }
        let hash = key.bytes().fold(0usize, |acc, byte| {
            acc.wrapping_mul(31).wrapping_add(byte as usize)
        });
        project_color(hash % theme_core::IDENTITY_PALETTE_HEXES.len())
    }

    // ── テーマセレクタ（Picker・ライブプレビュー付き。⌘⇧T・M3） ──

    /// テーマセレクタを開く。組み込み + ユーザーテーマを Picker に並べ、選択移動で即プレビューする。
    pub(crate) fn open_theme_selector(
        &mut self,
        _: &ThemeSelector,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let themes = theme_core::available_themes(self.themes_dir(cx).as_deref());
        let items = themes
            .iter()
            .enumerate()
            .map(|(id, (name, source))| {
                let detail = match source {
                    ThemeSource::BuiltIn(_) => i18n::t!("theme.builtin"),
                    ThemeSource::User(_) => i18n::t!("theme.user"),
                };
                PickerItem::new(id, name.clone()).with_detail(detail)
            })
            .collect();
        self.overlays.picker_themes = themes;
        self.overlays.theme_before_preview = Some(self.theme_base.clone());
        self.open_picker(
            PickerMode::Themes,
            i18n::t!("theme.picker_placeholder"),
            items,
            window,
            cx,
        );
    }

    /// ユーザーテーマの置き場（[`settings::user_themes_dir`]）。永続化しない窓（撮影・テスト）では None。
    pub(crate) fn themes_dir(&self, cx: &App) -> Option<PathBuf> {
        self.persistence.session_writer.as_ref()?;
        settings::user_themes_dir(cx)
    }

    /// 上書き前のテーマに settings の `theme_overrides` を当てて適用する（テーマを読んだ経路はここを通す）。
    pub(crate) fn apply_base_theme(&mut self, base: Theme, cx: &mut Context<Self>) {
        let mut theme = base.clone();
        settings::apply_theme_overrides(&mut theme, cx);
        self.theme_base = base;
        self.apply_theme(theme, cx);
    }

    /// テーマを即時適用する（自身のクローム + エディタ + Agent パネル + Picker へ波及）。
    pub(crate) fn apply_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme.clone();
        // Chat の session は枠を持たないので添字の外（検索パネルの色引きは `get(index)` が `None`）。
        let sessions = self
            .project_sessions
            .sessions
            .iter()
            .chain(self.project_sessions.chat.iter())
            .enumerate();
        for (index, session) in sessions {
            for tab in &session.tabs {
                match &tab.content {
                    TabContent::Editor { editor, .. } => {
                        editor.update(cx, |editor, cx| editor.set_theme(theme.clone(), cx));
                    }
                    TabContent::Image(view) => {
                        view.update(cx, |view, cx| view.set_theme(theme.clone(), cx));
                    }
                    TabContent::Pdf(view) => {
                        view.update(cx, |view, cx| view.set_theme(theme.clone(), cx));
                    }
                    // session の `review` と同じ Entity（下でまとめて塗り直す）。
                    TabContent::Review(_) => {}
                    TabContent::Web { view, .. } => {
                        view.update(cx, |view, cx| view.set_theme(theme.clone(), cx));
                    }
                    // 端末は session の `terminal_dock` の物（下でドックごと塗り直す）。
                    TabContent::Terminal { .. } => {}
                }
            }
            if let Some(review) = &session.review {
                review.update(cx, |review, cx| review.set_theme(theme.clone(), cx));
            }
            if let Some(split) = &session.split_editor {
                split.update(cx, |editor, cx| editor.set_theme(theme.clone(), cx));
            }
            // ソース管理パネルの入力欄（コミットメッセージ / ブランチ名）も EditorView。
            let git_inputs: Vec<Entity<EditorView>> = {
                let panel = session.git_panel.read(cx);
                std::iter::once(panel.message.clone())
                    .chain(panel.branch_name.clone())
                    .collect()
            };
            for editor in git_inputs {
                editor.update(cx, |editor, cx| editor.set_theme(theme.clone(), cx));
            }
            for panel in &session.fleet_agents {
                panel.update(cx, |panel, cx| panel.set_theme(theme.clone(), cx));
            }
            if let Some(panel) = &session.search_panel {
                let accent = self
                    .project_sessions
                    .projects
                    .get(index)
                    .map(|slot| slot.color)
                    .unwrap_or_else(|| project_color(index));
                panel.update(cx, |panel, cx| panel.set_theme(theme.clone(), accent, cx));
            }
            session
                .terminal_dock
                .update(cx, |dock, cx| dock.set_theme(theme.clone(), cx));
            session
                .tests_dock
                .update(cx, |dock, cx| dock.set_theme(theme.clone(), cx));
        }
        if let Some(picker) = &self.overlays.picker {
            picker.update(cx, |picker, cx| picker.set_theme(theme.clone(), cx));
        }
        if let Some(state) = &self.buffer_search {
            for input in [&state.query_input, &state.replace_input] {
                input.update(cx, |input, cx| input.set_theme(theme.clone(), cx));
            }
        }
        // どこからでも呼べる端末（O24・C13）はプロジェクトに属さないので、ここで塗り直す。
        if let Some(floating) = &self.chrome.floating_terminal {
            let accent = theme.fg2;
            floating.dock.update(cx, |dock, cx| {
                dock.set_theme(theme.clone(), cx);
                dock.set_accent(accent, cx);
            });
        }
        cx.notify();
    }

    /// ハイライト移動でプレビュー適用する（保存しない）。
    pub(crate) fn preview_theme(&mut self, id: usize, cx: &mut Context<Self>) {
        if let Some((_, source)) = self.overlays.picker_themes.get(id) {
            if let Ok(theme) = Theme::load(source) {
                self.apply_base_theme(theme, cx);
            }
        }
    }
    /// テーマを確定する（適用 + 設定へ theme 名を保存＝再起動でも効く）。
    pub(crate) fn commit_theme(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some((_, source)) = self.overlays.picker_themes.get(id).cloned() else {
            return;
        };
        let Ok(theme) = Theme::load(&source) else {
            return;
        };
        let name = theme.name.to_string();
        self.apply_base_theme(theme, cx);
        self.overlays.theme_before_preview = None;
        // set_user_value = 永続化 + global 即時 reload（設定画面のテーマチップも同じ描画で追従する）。
        let result = settings::set_user_value(cx, "theme", serde_json::Value::String(name));
        self.report_settings_save(result, cx);
    }

    pub(crate) fn open_picker(
        &mut self,
        mode: PickerMode,
        placeholder: String,
        items: Vec<PickerItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let theme = self.theme.clone();
        let accent = self
            .active_slot()
            .map(|slot| slot.color)
            .unwrap_or_else(|| project_color(0));
        // 入力欄は IME の正しい 1 行入力（日本語の変換・貼り付け・選択しての置き換えが効く）。
        // ⏎ は Submit で受ける（変換確定の ⏎ では出ない）。
        let input = cx.new(|cx| {
            let mut input = EditorView::plain(theme.clone(), accent, true, cx);
            input.set_typography(PICKER_INPUT_FONT_SIZE, 4, cx);
            input
        });
        let picker = cx.new(|cx| {
            let mut picker = Picker::new(placeholder, items, theme, accent, cx);
            picker.set_input(input.clone().into(), cx);
            picker
        });
        window.focus(&input.read(cx).focus_handle(cx), cx);
        self.overlays.picker_subscriptions = vec![
            cx.subscribe_in(&picker, window, Self::on_picker_event),
            cx.observe(&input, |workspace, input, cx| {
                workspace.on_picker_input_changed(&input, cx)
            }),
            cx.subscribe(&input, |workspace, _input, event: &ComposerEvent, cx| {
                if *event == ComposerEvent::Submit {
                    if let Some(picker) = workspace.overlays.picker.clone() {
                        picker.update(cx, |picker, cx| picker.confirm_selected(cx));
                    }
                }
            }),
        ];
        self.overlays.picker_mode = mode;
        self.overlays.picker = Some(picker);
        self.overlays.picker_input = Some(input);
        cx.notify();
    }

    /// Picker の入力欄が変わった（打鍵・貼り付け・取り消し・変換）。変換中は絞り込まずに確定を待つ
    /// （ローマ字・かなの途中で並びを跳ねさせない）。キャレットの点滅など中身が同じ通知は無視する。
    fn on_picker_input_changed(&mut self, input: &Entity<EditorView>, cx: &mut Context<Self>) {
        let Some(picker) = self.overlays.picker.clone() else {
            return;
        };
        let (empty, composing, query) = {
            let input = input.read(cx);
            (
                input.buffer().len_bytes() == 0,
                input.has_marked_text(),
                input.first_line_text(),
            )
        };
        picker.update(cx, |picker, cx| {
            picker.set_input_empty(empty, cx);
            if !composing && picker.query() != query {
                picker.set_query(query, cx);
            }
        });
    }

    /// Picker の語をプログラムから入れる（開発プローブ用）。入力欄にも同じ語を入れて見た目を揃え、
    /// 絞り込みはその場で済ませる（直後の確定が絞り込んだ後の行を選ぶ）。
    pub(crate) fn set_picker_query(&mut self, query: &str, cx: &mut Context<Self>) {
        if let Some(input) = self.overlays.picker_input.clone() {
            input.update(cx, |input, cx| input.set_plain_text(query, cx));
        }
        if let Some(picker) = self.overlays.picker.clone() {
            picker.update(cx, |picker, cx| {
                picker.set_input_empty(query.is_empty(), cx);
                picker.set_query(query, cx);
            });
        }
    }

    /// Picker の入力欄で変換中（未確定の文字がある）か。
    fn picker_input_composing(&self, cx: &App) -> bool {
        self.overlays
            .picker_input
            .as_ref()
            .is_some_and(|input| input.read(cx).has_marked_text())
    }

    /// Picker を置く面。入力欄の束（↑↓・⇧⏎・tab・esc・⌘⏎・⌘V）を入力欄より先に受けて、
    /// 選択の移動・確定・閉じるへ回す（入力欄は 1 行なので改行やインデントは入れない）。
    pub(crate) fn render_picker(
        &self,
        picker: Entity<Picker>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let up = picker.clone();
        let down = picker.clone();
        let secondary = picker.clone();
        div()
            .absolute()
            .inset_0()
            .capture_action(move |_: &editor_view::MoveUp, _window, cx| {
                cx.stop_propagation();
                up.update(cx, |picker, cx| picker.select_previous(cx));
            })
            .capture_action(move |_: &editor_view::MoveDown, _window, cx| {
                cx.stop_propagation();
                down.update(cx, |picker, cx| picker.select_next(cx));
            })
            .capture_action(|_: &editor_view::InsertNewline, _window, cx| {
                cx.stop_propagation();
            })
            .capture_action(|_: &editor_view::TabIndent, _window, cx| {
                cx.stop_propagation();
            })
            .capture_action(|_: &editor_view::Outdent, _window, cx| {
                cx.stop_propagation();
            })
            // ⌘V は 1 行目だけ（改行を含む語は 1 行の欄に入れない）。
            .capture_action(cx.listener(|this, _: &editor_view::Paste, _window, cx| {
                cx.stop_propagation();
                let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
                    return;
                };
                let line = text.lines().next().unwrap_or_default().to_string();
                if let Some(input) = this.overlays.picker_input.clone() {
                    input.update(cx, |input, cx| input.insert_text(&line, cx));
                }
            }))
            // ⌘⏎ = 副確定（新しいウィンドウで開く等）。入力欄の Editor 文脈では agent::SubmitPrompt。
            .capture_action(move |_: &agent_panel::SubmitPrompt, _window, cx| {
                cx.stop_propagation();
                secondary.update(cx, |picker, cx| picker.confirm_selected_secondary(cx));
            })
            // esc（入力欄は複数カーソルを畳む時以外 `editor::Cancel` を親へ流す）。変換中の esc は
            // 変換の取り消し（IME の物）。
            .on_action(cx.listener(|this, _: &editor_view::Cancel, _window, cx| {
                if this.picker_input_composing(cx) {
                    return;
                }
                if let Some(picker) = this.overlays.picker.clone() {
                    picker.update(cx, |picker, cx| picker.dismiss(cx));
                }
            }))
            .child(picker)
    }

    pub(crate) fn on_picker_event(
        &mut self,
        _picker: &Entity<Picker>,
        event: &PickerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            // テーマセレクタのみ、ハイライト移動で即プレビュー（ライブプレビュー）。
            PickerEvent::Highlighted(id) => {
                if self.overlays.picker_mode == PickerMode::Themes {
                    self.preview_theme(*id, cx);
                }
            }
            // ⌘⏎ = 新しいウィンドウで開く（VSCode の Open Recent 互換）。対応する行は
            // ランチャーの「最近（ローカル）」のみ。他は通常確定と同じ扱いに落とす。
            PickerEvent::ConfirmedSecondary(id) => {
                let id = *id;
                if self.overlays.picker_mode == PickerMode::OpenLauncher {
                    if let Some(OpenRow::RecentLocal(path)) = self.picker_open_rows.get(id).cloned()
                    {
                        self.close_picker(window, cx);
                        let host: Arc<dyn Host> = host::LocalHost::shared();
                        self.record_recent_project(host.as_ref(), &path, cx);
                        self.open_source_as_window(ProjectSource::local(path), cx);
                        return;
                    }
                }
                self.on_picker_event(_picker, &PickerEvent::Confirmed(id), window, cx);
            }
            PickerEvent::Confirmed(id) => {
                let id = *id;
                let mode = self.overlays.picker_mode;
                // ⌘P の一致なしの行は Picker を閉じない（2 回目を探して同じ場所に足す）。
                if mode == PickerMode::Files
                    && (id == FINDER_ACTION_SEARCH_IGNORED || id == FINDER_ACTION_IGNORED_EMPTY)
                {
                    if id == FINDER_ACTION_SEARCH_IGNORED {
                        self.search_ignored_files(cx);
                    }
                    return;
                }
                // URL 入力は行ではなく入力欄の中身が答え（閉じる前に読む）。
                let query = _picker.read(cx).query().to_string();
                self.close_picker(window, cx);
                match mode {
                    PickerMode::PreviewUrl => self.confirm_localhost_input(&query, window, cx),
                    PickerMode::Fonts => self.commit_font(id, cx),
                    PickerMode::Shells => self.commit_shell(id, cx),
                    PickerMode::ShellsForNewTerminal => {
                        self.commit_new_terminal_shell(id, window, cx)
                    }
                    PickerMode::Files => {
                        // 空プロジェクトの作成アクション（番兵 id）: エクスプローラの
                        // インライン命名へ繋ぐ（命名入力が見えるよう左ドックは開く）。
                        if id == FINDER_ACTION_NEW_FILE || id == FINDER_ACTION_NEW_DIR {
                            let Some(root) = self
                                .active_worktree()
                                .map(|worktree| worktree.root().to_path_buf())
                            else {
                                return;
                            };
                            let kind = if id == FINDER_ACTION_NEW_FILE {
                                NamingKind::NewFile
                            } else {
                                NamingKind::NewDir
                            };
                            self.chrome.show_left = true;
                            self.start_naming(kind, root, true, window, cx);
                            return;
                        }
                        if let Some(path) = self.overlays.picker_files.get(id).cloned() {
                            self.record_nav_position(cx); // ⌘P もナビ履歴へ
                            self.open_file(path, window, cx);
                        }
                    }
                    PickerMode::Projects => {
                        // id >= 1000 は worktree 行（M12-12）: レール切替 or 新窓で開く。
                        if id >= 1000 {
                            if let Some((path, _)) =
                                self.picker_worktree_rows.get(id - 1000).cloned()
                            {
                                self.open_worktree_target(path, None, window, cx);
                            }
                        } else {
                            self.switch_project(id, window, cx);
                        }
                    }
                    PickerMode::Themes => self.commit_theme(id, cx),
                    PickerMode::Symbols => {
                        if let (Some(row), Some(editor)) = (
                            self.picker_symbol_rows.get(id).copied(),
                            self.active_editor(),
                        ) {
                            self.record_nav_position(cx);
                            editor.update(cx, |view, cx| view.reveal_position(row, 0, cx));
                        }
                    }
                    PickerMode::WorkspaceSymbols => {
                        if let Some((path, line, character)) =
                            self.picker_workspace_symbols.get(id).cloned()
                        {
                            self.record_nav_position(cx);
                            self.open_file_then(path, window, cx, move |editor, cx| {
                                editor.reveal_lsp_position(line, character, cx)
                            });
                        }
                    }
                    PickerMode::Commands => {
                        // 設定で足したエージェントの「新しいスレッド（…）」（H1）。
                        if let Some(label) =
                            id.checked_sub(PALETTE_CUSTOM_AGENT_ROW)
                                .and_then(|position| {
                                    self.overlays.picker_agent_threads.get(position).cloned()
                                })
                        {
                            self.new_agent_thread_with(&label, cx);
                            return;
                        }
                        // パレットは既に閉じた（上の close_picker）ので、フォーカスは
                        // エディタへ戻っている = Editor/Workspace コンテキストで解決される。
                        if let Some(entry) = COMMAND_REGISTRY.get(id) {
                            match cx.build_action(entry.action_name, None) {
                                Ok(action) => window.dispatch_action(action, cx),
                                Err(error) => eprintln!(
                                    "パレット: {} を解決できない: {error}",
                                    entry.action_name
                                ),
                            }
                        }
                    }
                    // 「接続を確かめる」で開いた時は、選んだ先を試すだけ（開かない・手入力の行は無視）。
                    PickerMode::SshHosts if std::mem::take(&mut self.picker_ssh_testing) => {
                        let uri = match self.picker_ssh_recent.get(id) {
                            Some(uri) => Some(uri.clone()),
                            None => self
                                .picker_ssh_hosts
                                .get(id - self.picker_ssh_recent.len())
                                .map(|host| format!("ssh://{}", host.alias)),
                        };
                        if let Some(uri) = uri {
                            self.test_ssh_uri(uri, cx);
                        }
                    }
                    PickerMode::SshHosts => {
                        // 前半 id = 最近のリモートプロジェクト（履歴・直接接続・#5）。
                        if let Some(uri) = self.picker_ssh_recent.get(id).cloned() {
                            self.connect_ssh_and_open(uri, cx);
                        } else {
                            // 後半 id = config ホスト（recent 分ずらす）+ 末尾の手入力。
                            let host_id = id - self.picker_ssh_recent.len();
                            match self.picker_ssh_hosts.get(host_id) {
                                Some(host) => {
                                    let alias = host.alias.clone();
                                    // 前回パスがあれば即接続（#2d・打たずに繋がる）。無ければパス入力へ。
                                    let last_path =
                                        self.persistence.storage.as_ref().and_then(|storage| {
                                            storage.host_last_path(&alias).ok().flatten()
                                        });
                                    match last_path {
                                        Some(path) => self.connect_ssh_and_open(
                                            format!("ssh://{alias}{path}"),
                                            cx,
                                        ),
                                        // 前回パスが無ければ home に直接接続（標準 SSH と同じ「ホスト選ぶ→home」・#5）。
                                        None => {
                                            self.connect_ssh_and_open(format!("ssh://{alias}"), cx)
                                        }
                                    }
                                }
                                // 最後の「＋ 接続先を登録…」（O37・G01）。
                                None if host_id > self.picker_ssh_hosts.len() => {
                                    self.open_ssh_register(window, cx)
                                }
                                // 末尾の「手入力」= 空の ssh:// 入力バー。
                                None => {
                                    self.open_ssh_input_seeded("ssh://".to_string(), window, cx)
                                }
                            }
                        }
                    }
                    PickerMode::OpenLauncher => match self.picker_open_rows.get(id).cloned() {
                        Some(OpenRow::OpenFolder) => self.add_project_via_dialog(cx),
                        Some(OpenRow::OpenFile) => self.open_file_from_launcher(cx),
                        Some(OpenRow::ConnectRemote) => {
                            self.open_ssh_host_picker(&RemoteSsh, window, cx)
                        }
                        Some(OpenRow::RecentLocal(path)) => self.add_project_slot(path, cx),
                        Some(OpenRow::RecentRemote(uri)) => self.connect_ssh_and_open(uri, cx),
                        None => {}
                    },
                }
            }
            PickerEvent::Dismissed => {
                // テーマセレクタを中止したらプレビューを元へ戻す。
                if self.overlays.picker_mode == PickerMode::Themes {
                    if let Some(theme) = self.overlays.theme_before_preview.take() {
                        self.apply_base_theme(theme, cx);
                    }
                }
                self.close_picker(window, cx);
            }
        }
    }

    pub(crate) fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlays.picker = None;
        self.overlays.picker_input = None;
        self.overlays.picker_subscriptions.clear();
        match self.active_editor() {
            Some(editor) => {
                let handle = editor.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
            }
            None => window.focus(&self.focus_handle, cx),
        }
        cx.notify();
    }

    // ── プロジェクト横断検索パネル（⌘⇧F・M6） ──

    pub(crate) fn search_return_focus(&self, cx: &App) -> FocusHandle {
        self.active_editor()
            .map(|editor| editor.read(cx).focus_handle(cx))
            .unwrap_or_else(|| self.focus_handle.clone())
    }

    pub(crate) fn install_search_panel(
        &mut self,
        panel: Entity<SearchPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        PanelRegistry::bind_search(&panel, cx);
        let focus = panel.read(cx).focus_handle();
        self.search_panel = Some(panel);
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(crate) fn show_search_results(
        &mut self,
        query: String,
        results: Vec<search::FileMatch>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(slot) = self.active_slot() else {
            return;
        };
        let host = slot.worktree.host().clone();
        let root = slot.worktree.root().to_path_buf();
        let theme = self.theme.clone();
        let accent = self.accent();
        let return_focus = self.search_return_focus(cx);
        let panel = cx.new(|cx| {
            SearchPanel::with_results(host, root, query, results, theme, accent, return_focus, cx)
        });
        self.install_search_panel(panel, window, cx);
    }

    pub(crate) fn on_search_panel_event(
        &mut self,
        panel: Entity<SearchPanel>,
        event: &SearchPanelEvent,
        cx: &mut Context<Self>,
    ) {
        let session_index = self
            .project_sessions
            .sessions
            .iter()
            .position(|session| session.search_panel.as_ref() == Some(&panel))
            .unwrap_or(self.project_sessions.active);
        match event {
            SearchPanelEvent::OpenMatch { path, line, column } => {
                self.project_sessions.sessions[session_index].pending_navigation =
                    Some((path.clone(), *line, *column));
                self.project_sessions.sessions[session_index].search_panel = None;
            }
            SearchPanelEvent::Dismissed => {
                self.project_sessions.sessions[session_index].search_panel = None
            }
        }
        cx.notify();
    }

    pub(crate) fn open_project_search(
        &mut self,
        _: &ProjectSearch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(panel) = &self.search_panel {
            window.focus(&panel.read(cx).focus_handle(), cx);
            return;
        }
        let Some(slot) = self.active_slot() else {
            return;
        };
        let host = slot.worktree.host().clone();
        let root = slot.worktree.root().to_path_buf();
        let theme = self.theme.clone();
        let accent = self.accent();
        let return_focus = self.search_return_focus(cx);
        let panel = cx.new(|cx| SearchPanel::new(host, root, theme, accent, return_focus, cx));
        self.install_search_panel(panel, window, cx);
    }

    /// エクスプローラの「フォルダ内を検索」（D18）: ⌘⇧F の検索パネルを、そのフォルダに絞った
    /// 状態で開く（既に開いていれば範囲だけ差し替える）。範囲はパネルのチップで外せる。
    pub(crate) fn open_folder_search(
        &mut self,
        folder: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hide_context_menu(cx);
        if self.search_panel.is_none() {
            self.open_project_search(&ProjectSearch, window, cx);
        }
        let Some(panel) = self.search_panel.clone() else {
            return;
        };
        panel.update(cx, |panel, cx| panel.set_scope(Some(folder), cx));
        window.focus(&panel.read(cx).focus_handle(), cx);
        cx.notify();
    }

    // ── ⌘F バッファ内検索/置換（M10） ──

    pub(crate) fn open_buffer_search(
        &mut self,
        _: &BufferSearch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_buffer_search_impl(false, window, cx);
    }

    pub(crate) fn open_buffer_replace(
        &mut self,
        _: &BufferReplace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_buffer_search_impl(true, window, cx);
    }

    /// ⌘F / ⌥⌘F。閉じていれば現在位置を保存して開く（単一行の選択があればクエリ初期値に）。
    /// 開いていればフォーカスを付け直すだけ（⌥⌘F は置換行も出す）。
    pub(crate) fn open_buffer_search_impl(
        &mut self,
        with_replace: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.active_editor() else {
            return;
        };
        let seed = {
            let view = editor.read(cx);
            view.buffer()
                .selections()
                .first()
                .copied()
                .filter(|selection| !selection.is_empty())
                .map(|selection| view.buffer().text_range(selection.range()))
                .filter(|text| !text.contains('\n') && text.len() <= 200)
        };
        if self.buffer_search.is_none() {
            let query_input = self.new_buffer_search_input(cx);
            let replace_input = self.new_buffer_search_input(cx);
            let subscriptions = vec![
                cx.observe(&query_input, |this, _input, cx| {
                    this.on_buffer_search_input_changed(cx)
                }),
                cx.observe(&replace_input, |this, _input, cx| {
                    this.on_buffer_search_input_changed(cx)
                }),
                // ⏎（変換確定の ⏎ では出ない）= 検索語は次へ・置換は 1 件置換して次へ。
                cx.subscribe(&query_input, |this, _input, event: &ComposerEvent, cx| {
                    if *event == ComposerEvent::Submit {
                        this.step_buffer_match(1, cx);
                    }
                }),
                cx.subscribe(&replace_input, |this, _input, event: &ComposerEvent, cx| {
                    if *event == ComposerEvent::Submit {
                        this.replace_current_buffer_match(cx);
                    }
                }),
                // 打つ先（枠の色・⏎ の意味）はフォーカスのある欄。
                cx.on_focus(
                    &query_input.read(cx).focus_handle(cx),
                    window,
                    |this, _window, cx| this.set_buffer_search_editing_replace(false, cx),
                ),
                cx.on_focus(
                    &replace_input.read(cx).focus_handle(cx),
                    window,
                    |this, _window, cx| this.set_buffer_search_editing_replace(true, cx),
                ),
            ];
            self.buffer_search = Some(BufferSearchState {
                query: String::new(),
                replace: String::new(),
                case_sensitive: false,
                is_regex: false,
                show_replace: with_replace,
                editing_replace: with_replace,
                matches: Vec::new(),
                truncated: false,
                current: 0,
                error: None,
                computed_for: None,
                saved_position: editor.read(cx).position_snapshot(),
                query_input,
                replace_input,
                _subscriptions: subscriptions,
            });
        }
        if let Some(state) = self.buffer_search.as_mut() {
            state.show_replace |= with_replace;
            state.editing_replace = with_replace;
            if let Some(seed) = seed {
                state
                    .query_input
                    .update(cx, |input, cx| input.set_plain_text(&seed, cx));
                state.query = seed;
            }
        }
        self.focus_buffer_search_field(window, cx);
        self.refresh_buffer_search(true, cx);
        cx.notify();
    }

    /// ⌘F バーの 1 行入力欄を作る（⏎ は改行せず `ComposerEvent::Submit` で親へ）。
    fn new_buffer_search_input(&self, cx: &mut Context<Self>) -> Entity<EditorView> {
        let theme = self.theme.clone();
        let accent = self.accent();
        cx.new(|cx| {
            let mut input = EditorView::plain(theme, accent, true, cx);
            input.set_typography(BUFFER_SEARCH_FONT_SIZE, 4, cx);
            input
        })
    }

    /// ⌘F バーを閉じる。`restore` = 開いた時の位置へ戻す（Esc）。×クリックは現在位置のまま閉じる。
    pub(crate) fn close_buffer_search(
        &mut self,
        restore: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.buffer_search.take() else {
            return;
        };
        if let Some(editor) = self.active_editor() {
            editor.update(cx, |editor, cx| {
                editor.set_search_ranges(Vec::new(), cx);
                if restore {
                    editor.restore_position(&state.saved_position, cx);
                }
            });
            let handle = editor.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        } else {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    /// アクティブエディタが変わる操作（タブ切替・タブ閉じ・プロジェクト切替/再読込）では
    /// ⌘F バーを畳む（マッチはエディタ毎の状態なので持ち越さない。位置復帰もしない）。
    pub(crate) fn dismiss_buffer_search(&mut self, cx: &mut Context<Self>) {
        if self.buffer_search.take().is_some() {
            for tab in &self.tabs {
                if let Some(editor) = tab.editor() {
                    editor.update(cx, |editor, cx| editor.set_search_ranges(Vec::new(), cx));
                }
            }
            cx.notify();
        }
    }

    /// ⌘F の検索を再計算する。(バッファ version, クエリ, トグル) が前回と同じならスキップ
    /// （エディタの observe は blink でも発火するため）。`reveal` = 現在マッチを選択して画面内へ。
    pub(crate) fn refresh_buffer_search(&mut self, reveal: bool, cx: &mut Context<Self>) {
        self.refresh_buffer_search_from(None, reveal, cx);
    }

    /// [`Self::refresh_buffer_search`] の anchor 指定版。`anchor` 以降で最初のマッチを現在マッチに
    /// する（None = 前回の現在マッチの開始位置 → 無ければエディタのキャレット位置）。
    pub(crate) fn refresh_buffer_search_from(
        &mut self,
        anchor_override: Option<usize>,
        reveal: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.active_editor() else {
            return;
        };
        let Some(state) = self.buffer_search.as_ref() else {
            return;
        };
        let (version, caret, text) = {
            let view = editor.read(cx);
            let caret = view
                .buffer()
                .selections()
                .first()
                .map(|s| s.start())
                .unwrap_or(0);
            (view.buffer().version(), caret, view.buffer().text())
        };
        let key = (
            version,
            state.query.clone(),
            state.case_sensitive,
            state.is_regex,
        );
        if state.computed_for.as_ref() == Some(&key) {
            if reveal {
                self.reveal_current_buffer_match(cx);
            }
            return;
        }
        let anchor = anchor_override
            .or_else(|| state.matches.get(state.current).map(|range| range.start))
            .unwrap_or(caret);
        let (ranges, truncated, error) =
            match search::SearchQuery::new(&state.query, state.is_regex, state.case_sensitive) {
                Ok(query) => {
                    let mut ranges = query.find_in(&text, BUFFER_SEARCH_MAX + 1);
                    let truncated = ranges.len() > BUFFER_SEARCH_MAX;
                    ranges.truncate(BUFFER_SEARCH_MAX);
                    (ranges, truncated, None)
                }
                Err(error) => (
                    Vec::new(),
                    false,
                    Some(SharedString::from(format!("{error:#}"))),
                ),
            };
        // anchor 以降で最初のマッチを現在に（末尾を越えたら先頭へ回る）。
        let current = {
            let position = ranges.partition_point(|range| range.start < anchor);
            if position >= ranges.len() {
                0
            } else {
                position
            }
        };
        if let Some(state) = self.buffer_search.as_mut() {
            state.matches = ranges.clone();
            state.truncated = truncated;
            state.error = error;
            state.current = current;
            state.computed_for = Some(key);
        }
        editor.update(cx, |editor, cx| editor.set_search_ranges(ranges, cx));
        if reveal {
            self.reveal_current_buffer_match(cx);
        }
        cx.notify();
    }

    /// 現在マッチを選択して画面内へ（可視域外なら中央へスクロール）。
    pub(crate) fn reveal_current_buffer_match(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor() else {
            return;
        };
        let Some(range) = self
            .buffer_search
            .as_ref()
            .and_then(|state| state.matches.get(state.current).cloned())
        else {
            return;
        };
        editor.update(cx, |editor, cx| editor.select_byte_range(range, cx));
    }

    /// 次/前のマッチへ（Enter / ⇧Enter・‹ ›。端で回る）。
    pub(crate) fn step_buffer_match(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.refresh_buffer_search(false, cx);
        let Some(state) = self.buffer_search.as_mut() else {
            return;
        };
        let len = state.matches.len();
        if len == 0 {
            return;
        }
        state.current = (state.current as isize + delta).rem_euclid(len as isize) as usize;
        self.reveal_current_buffer_match(cx);
        cx.notify();
    }

    /// 現在マッチ 1 件を置換して次のマッチへ進む。
    pub(crate) fn replace_current_buffer_match(&mut self, cx: &mut Context<Self>) {
        self.refresh_buffer_search(false, cx);
        let Some(editor) = self.active_editor() else {
            return;
        };
        let Some((range, replacement)) = self.buffer_search.as_ref().and_then(|state| {
            state
                .matches
                .get(state.current)
                .cloned()
                .map(|range| (range, state.replace.clone()))
        }) else {
            return;
        };
        editor.update(cx, |editor, cx| {
            editor.replace_ranges(&[range.clone()], &replacement, cx)
        });
        // 挿入末尾の直後を anchor に再計算（置換文字列がパターンに再マッチしても足踏みしない）。
        self.refresh_buffer_search_from(Some(range.start + replacement.len()), true, cx);
    }

    /// 全マッチを 1 Transaction で置換する（undo 一発で全部戻る）。表示上限より多くても全件対象。
    pub(crate) fn replace_all_buffer_matches(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor() else {
            return;
        };
        let Some((query_text, is_regex, case_sensitive, replacement)) =
            self.buffer_search.as_ref().map(|state| {
                (
                    state.query.clone(),
                    state.is_regex,
                    state.case_sensitive,
                    state.replace.clone(),
                )
            })
        else {
            return;
        };
        if query_text.is_empty() {
            return;
        }
        let Ok(query) = search::SearchQuery::new(&query_text, is_regex, case_sensitive) else {
            return;
        };
        editor.update(cx, |editor, cx| {
            let text = editor.buffer().text();
            let ranges = query.find_in(&text, usize::MAX);
            if !ranges.is_empty() {
                editor.replace_ranges(&ranges, &replacement, cx);
            }
        });
        self.refresh_buffer_search(false, cx);
        cx.notify();
    }

    /// 大小区別トグル（⌘F バー。切替後は即再検索）。
    pub(crate) fn toggle_buffer_search_case(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = self.buffer_search.as_mut() {
            state.case_sensitive = !state.case_sensitive;
        }
        self.refresh_buffer_search(true, cx);
    }

    /// 正規表現トグル（⌘F バー。切替後は即再検索）。
    pub(crate) fn toggle_buffer_search_regex(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = self.buffer_search.as_mut() {
            state.is_regex = !state.is_regex;
        }
        self.refresh_buffer_search(true, cx);
    }

    /// ⌘F バーの入力欄が変わった（打鍵・貼り付け・取り消し・変換の確定）。変換中は探し直さずに
    /// 確定を待つ。キャレットの点滅など中身が同じ通知は無視する。
    pub(crate) fn on_buffer_search_input_changed(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.buffer_search.as_mut() else {
            return;
        };
        let committed_text = |input: &Entity<EditorView>, cx: &App| {
            let input = input.read(cx);
            (!input.has_marked_text()).then(|| input.plain_text())
        };
        if let Some(replace) = committed_text(&state.replace_input, cx) {
            if replace != state.replace {
                state.replace = replace;
                cx.notify();
            }
        }
        let Some(query) = committed_text(&state.query_input, cx) else {
            return;
        };
        if query != state.query {
            state.query = query;
            self.refresh_buffer_search(true, cx);
        }
    }

    /// ⌘F バーの打つ先の欄（置換行が出ていない時は検索語）。
    fn active_buffer_search_input(&self) -> Option<&Entity<EditorView>> {
        self.buffer_search.as_ref().map(|state| {
            if state.editing_replace && state.show_replace {
                &state.replace_input
            } else {
                &state.query_input
            }
        })
    }

    /// ⌘F バーの打つ先の欄で変換中（未確定の文字がある）か。
    pub(crate) fn buffer_search_composing(&self, cx: &App) -> bool {
        self.active_buffer_search_input()
            .is_some_and(|input| input.read(cx).has_marked_text())
    }

    /// 打つ先（検索語 / 置換）を切り替える。
    pub(crate) fn set_buffer_search_editing_replace(
        &mut self,
        editing_replace: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.buffer_search.as_mut() {
            if state.editing_replace != editing_replace {
                state.editing_replace = editing_replace;
                cx.notify();
            }
        }
    }

    /// ⌘F バーの打つ先の欄へフォーカスを付ける。
    pub(crate) fn focus_buffer_search_field(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self.active_buffer_search_input() {
            window.focus(&input.read(cx).focus_handle(cx), cx);
        }
    }

    /// Tab / ⇧Tab: 置換行が出ていれば打つ先の欄を入れ替える。
    pub(crate) fn toggle_buffer_search_field(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.buffer_search.as_mut() else {
            return;
        };
        if state.show_replace {
            state.editing_replace = !state.editing_replace;
            self.focus_buffer_search_field(window, cx);
            cx.notify();
        }
    }

    /// 開発用: アクティブエディタの (row, col)（0 始まり）へキャレットを置き `text` をタイプする。
    /// [`EditorInputEvent::Typed`] が発火する＝補完の自動トリガをオフスクリーンで検証する用。
    #[cfg(debug_assertions)]
    pub fn debug_type_probe(
        &mut self,
        row: usize,
        column: usize,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.active_editor() else {
            return;
        };
        let handle = editor.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        editor.update(cx, |view, cx| {
            view.reveal_position(row, column, cx);
            view.insert_text(&text, cx);
        });
    }

    /// 開発用: インライン命名を Enter 確定する（オフスクリーン検証）。
    #[cfg(debug_assertions)]
    pub fn debug_confirm_naming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.explorer_naming(cx).is_some() {
            self.confirm_naming(window, cx);
        }
    }

    /// 開発用: (row,col) にキャレットを置いて rename を実行する（オフスクリーン検証）。
    #[cfg(debug_assertions)]
    pub fn debug_rename_probe(
        &mut self,
        row: usize,
        column: usize,
        new_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = self.active_editor() {
            editor.update(cx, |view, cx| view.reveal_position(row, column, cx));
        }
        self.perform_rename(new_name, window, cx);
    }

    /// 開発用: (row,col) で ⌘. を開く（オフスクリーン検証）。
    #[cfg(debug_assertions)]
    pub fn debug_code_actions_probe(
        &mut self,
        row: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = self.active_editor() {
            editor.update(cx, |view, cx| view.reveal_position(row, column, cx));
        }
        self.open_code_actions(&CodeActions, window, cx);
    }

    /// 開発用: ⌘. ポップアップの選択中アクションを確定して保存する（オフスクリーン検証）。
    #[cfg(debug_assertions)]
    pub fn debug_confirm_code_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.code_actions.is_some() {
            self.confirm_code_action(window, cx);
        }
        if let Some(editor) = self.active_editor() {
            editor.update(cx, |view, cx| view.save_now(cx));
        }
    }

    // 開発用: (row,col) で ⇧F12 参照検索を実行する（オフスクリーン検証）。
    #[cfg(debug_assertions)]
    pub fn debug_references_probe(
        &mut self,
        row: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = self.active_editor() {
            editor.update(cx, |view, cx| view.reveal_position(row, column, cx));
        }
        self.find_references(&FindReferences, window, cx);
    }

    // ターミナルの file:line リンク（M13）。相対パスはアクティブプロジェクトの root 基準。
    // subscribe に window が無いので pending_transient_tab と同様「次の render で消化」する。
}

/// パレットの「新しいスレッド（…）」のうち設定で足したエージェント（H1）の行の id の始まり。
/// コマンドの登録簿の番号（数百）と重ならないよう大きく離す。
pub(crate) const PALETTE_CUSTOM_AGENT_ROW: usize = 100_000;

/// ⌘P の並びの加点（D19）。あいまい一致のスコアはおおむね数十〜数百の幅なので、桁を分けて
/// 「最近開いたファイルは一致したものの中で必ず上」「無視されたファイル（2 回目）は必ず下」にする。
/// Picker の入力欄の字の大きさ（リストの行 12.5px より一回り大きく）。
const PICKER_INPUT_FONT_SIZE: f32 = 13.0;

/// 「＋」ランチャーに並べる最近使った項目の数。打てば名前とパスで絞り込むので多めに持つ。
const LAUNCHER_RECENT_LIMIT: usize = 100;

const FINDER_RECENT_BOOST: i32 = 10_000;
const FINDER_IGNORED_BOOST: i32 = -10_000;

/// 最近開いた順位 → 加点。新しいほど少しだけ上（同じくらいの一致なら新しい方）。
fn finder_recent_boost(rank: usize) -> i32 {
    let newer = ExplorerProject::RECENT_LIMIT.saturating_sub(rank) as i32;
    FINDER_RECENT_BOOST + newer * 2
}
