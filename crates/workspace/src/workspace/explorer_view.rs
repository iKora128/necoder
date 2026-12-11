use crate::workspace::*;

impl Workspace {
    pub(crate) fn render_explorer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.clone();
        let Some(slot) = self.active_slot() else {
            return div()
                .id("explorer-dock")
                .w(px(DOCK_WIDTH))
                .h_full()
                .flex_none()
                .bg(theme.bg0)
                .border_r_1()
                .border_color(theme.border);
        };
        // 表示モードで本体を切り替える。カラム表示は複数カラム分だけ横幅を広げる（Finder 風）。
        let body = match self.explorer_mode(cx) {
            ExplorerView::Tree => self.render_tree(slot, cx),
            ExplorerView::Columns => self.render_columns(slot, cx),
            ExplorerView::Icons => self.render_icons(slot, cx),
        };
        div()
            .id("explorer-dock")
            // エクスプローラを本物のキーの宛先にする（⌘Z = ファイル操作の取り消し・H30）。
            // keymap の `Explorer` コンテキストはここにフォーカスがある時だけ効くので、
            // エディタの ⌘Z（editor::Undo）とはぶつからない。
            .key_context("Explorer")
            .track_focus(&self.chrome.explorer_focus)
            .on_key_down(cx.listener(Self::on_explorer_key_down))
            .w(px(self.chrome.explorer_width))
            .h_full()
            .flex_none()
            .relative() // リサイズハンドルの絶対配置基準
            .flex()
            .flex_col()
            .bg(theme.bg0)
            .border_r_1()
            .border_color(theme.border)
            // エクスプローラを触った → ⌘W の宛先はエディタタブ（Agent 判定を下げる）。
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _window, _cx| this.agent_active = false),
            )
            // クリックしたらフォーカスもエクスプローラへ。押した瞬間ではなく click（離した時）で
            // 取るのは、行を composer へドラッグした時にフォーカスを奪わないため（ドラッグが成立すると
            // gpui は click を捨てる）。ファイルを開く click は行の側で止める（フォーカスはエディタへ）。
            .on_click(
                cx.listener(|this, _: &ClickEvent, window, cx| this.focus_explorer(window, cx)),
            )
            // 右クリックも同じ（メニューから「ゴミ箱に入れる」→ ⌘Z で戻せるように）。
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| this.focus_explorer(window, cx)),
            )
            .child(self.render_explorer_header(slot, cx))
            .child(body)
            .child(self.render_explorer_footer(cx))
            .child(self.left_dock_resize_handle(cx))
    }

    /// 左ドックの右縁リサイズハンドル（explorer / todo / git 共通・幅は `explorer_width` を共有）。
    /// 置く先のコンテナは `.relative()`（絶対配置の基準）であること。3 ビューは排他表示なので
    /// 同 id が同時に 2 つ出ることはない。
    pub(crate) fn left_dock_resize_handle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.clone();
        div()
            .id("left-dock-resize")
            .absolute()
            .top_0()
            .right(px(0.))
            .w(px(RESIZE_HANDLE_WIDTH))
            .h_full()
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(|style| style.bg(theme.border))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                    this.chrome.resizing_explorer = true;
                    this.chrome.resize_start_x = f32::from(event.position.x);
                    this.chrome.resize_start_width = this.chrome.explorer_width;
                    cx.notify();
                }),
            )
    }

    /// インライン命名の入力行（ツリー内に splice する・M10 ファイル操作）。見た目だけを持ち、
    /// キーの受け口（`naming.focus`）はツリーの外枠が持つ（[`Self::render_tree`]）。行は見えている
    /// 範囲でしか描かれないので、行に持たせるとスクロールで入力行が外れた瞬間にフォーカスを失う。
    pub(crate) fn render_naming_row(&self, depth: usize, cx: &App) -> gpui::AnyElement {
        let Some(naming) = self.explorer_naming(cx) else {
            return div().h(ui::row_height(cx, ROW_HEIGHT)).into_any_element();
        };
        let icon = match naming.kind {
            NamingKind::NewDir => "▸",
            _ => " ",
        };
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .h(ui::row_height(cx, ROW_HEIGHT))
            .pl(px(8. + depth as f32 * INDENT))
            .pr(px(8.))
            .child(
                div()
                    .flex_none()
                    .w(px(12.))
                    .text_size(px(10.))
                    .text_color(self.theme.fg2)
                    .child(icon),
            )
            .child(self.render_naming_field(&naming.value).flex_1())
            .into_any_element()
    }

    /// 命名の入力欄の見た目（アクセント枠 + 末尾のキャレットバー）。行・セル共通で、幅は置く側が決める。
    fn render_naming_field(&self, value: &str) -> gpui::Div {
        let theme = &self.theme;
        let accent = self.accent();
        div()
            .flex()
            .items_center()
            .h(px(19.))
            .px(px(6.))
            .rounded(px(4.))
            .bg(theme.bg1)
            .border_1()
            .border_color(accent)
            .text_size(px(12.))
            .text_color(theme.fg0)
            .overflow_hidden()
            .child(
                div()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(SharedString::from(value.to_string())),
            )
            .child(div().flex_none().w(px(1.5)).h(px(13.)).bg(accent))
    }

    /// D&D の受け面を付ける（エクスプローラ内の移動 = [`DraggedFile`] / Finder からの追加 =
    /// [`ExternalPaths`]・**コピー**）。どちらも同じ `target_dir` に落ちる。`strong` = フォルダ
    /// 行/セルの面（識別色 16%）・false = 余白（6%）。ファイル操作は local のみ（M10）なので、
    /// 接続先（`is_local` = false）では Finder からの追加だけを受けて**アップロード**にする（O37）。
    fn drop_into<E: InteractiveElement>(
        element: E,
        target_dir: PathBuf,
        color: Hsla,
        strong: bool,
        is_local: bool,
        cx: &mut Context<Self>,
    ) -> E {
        let alpha = if strong { 0.16 } else { 0.06 };
        let element =
            element.drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(color.alpha(alpha)));
        if !is_local {
            return element.on_drop(cx.listener(
                move |this, dropped: &ExternalPaths, _window, cx| {
                    this.upload_paths(dropped.paths().to_vec(), target_dir.clone(), cx);
                },
            ));
        }
        let move_target = target_dir.clone();
        element
            .drag_over::<DraggedFile>(move |style, _, _, _| style.bg(color.alpha(alpha)))
            .on_drop(cx.listener(move |this, dragged: &DraggedFile, window, cx| {
                this.move_entry_by_drop(dragged.source.clone(), move_target.clone(), window, cx);
            }))
            .on_drop(
                cx.listener(move |this, dropped: &ExternalPaths, _window, cx| {
                    this.copy_external_paths_by_drop(dropped.paths(), target_dir.clone(), cx);
                }),
            )
    }

    /// ツリー表示（縦）。行 = chevron + アイコン + 名前。
    ///
    /// **行は仮想化する**（D25・`uniform_list`）: 見えている範囲の行だけを組み立てるので、
    /// 何万行のフォルダを開いても 1 フレームの仕事は画面の行数ぶんで済む。行の並び
    /// （命名の入力行を差し込んだ後）だけを先に数え、中身は描く瞬間に組む。
    pub(crate) fn render_tree(
        &self,
        slot: &ProjectSlot,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let color = slot.color;
        let root = slot.worktree.root().to_path_buf();
        // インライン命名（M10）: rename は対象行を入力行に置き換え、New* は親フォルダ行の直後
        // （親がルートなら先頭）に入力行を挿す。
        let naming = self.explorer_naming(cx);
        let display_rows = explorer::tree_display_rows(
            &slot.explorer.rows,
            naming.as_ref().map(ExplorerNaming::placement),
            &root,
        );
        let widest_row = explorer::widest_display_row(&slot.explorer.rows, &display_rows);
        let row_count = display_rows.len();
        let list = gpui::uniform_list(
            "explorer-tree",
            row_count,
            cx.processor(move |this, range: Range<usize>, _window, cx| {
                this.render_tree_range(&display_rows, range, cx)
            }),
        )
        // 横スクロール可（VSCode/Zed 方式）。深い階層はインデントで右に押し出されるが、
        // 行は自然幅（min_w_full）＝切らずに全部並べ、あふれた分は横スクロールで読む。
        // 幅は見えていない行も含めて最も長くなりそうな行で測る（`widest_display_row`）。
        .with_horizontal_sizing_behavior(gpui::ListHorizontalSizingBehavior::Unconstrained)
        .with_width_from_item(widest_row)
        .track_scroll(&self.chrome.explorer_scroll)
        .size_full();
        let is_local = !slot.worktree.is_remote();
        let menu_root = root.clone();
        div()
            // min_h_0 は flex_col 親の中で縦スクロールを成立させるため（あふれ許可）。
            .id("explorer-tree-area")
            .flex_1()
            .min_h_0()
            // 命名の入力のキーはここで受ける（入力行がスクロールで描かれなくなっても外れない）。
            .when_some(naming.map(|naming| naming.focus), |element, focus| {
                element
                    .track_focus(&focus)
                    .on_key_down(cx.listener(Self::on_naming_key_down))
            })
            // 余白の右クリック = ルートのメニュー（空のフォルダでも新規作成・Finder へ行ける）。
            // 行の右クリックは行の側で止まる（`right_click_entry`）。
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.right_click_background(menu_root.clone(), event, window, cx)
                }),
            )
            // D&D の受け（Finder 風・M10 / 接続先はアップロード・O37）: 行の外（余白）へ落とす =
            // ルート直下へ。行側のドロップが先に消費する（gpui の on_drop は最内から bubble・消費で停止）。
            .map(|element| Self::drop_into(element, root.clone(), color, false, is_local, cx))
            .child(list)
            .into_any_element()
    }

    /// 仮想化したツリーの見えている範囲の行（`uniform_list` が描く直前に呼ぶ）。
    /// 返す要素の数は `range` と必ず揃える（ずれると後ろの行が 1 つずつ上へ詰まって見える）。
    fn render_tree_range(
        &self,
        display_rows: &[explorer::TreeDisplayRow],
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let Some(slot) = self.active_slot() else {
            return range.map(|_| div().into_any_element()).collect();
        };
        let theme = self.theme.clone();
        let color = slot.color;
        let selected = slot.explorer.selected.clone();
        let git_status = &self.repository.status;
        let root = slot.worktree.root().to_path_buf(); // ドラッグ時の @メンション相対パス用
        range
            .map(|display_index| match display_rows.get(display_index) {
                Some(explorer::TreeDisplayRow::Entry(index)) => slot
                    .explorer
                    .rows
                    .get(*index)
                    .map(|row| {
                        self.render_tree_row(
                            slot, *index, row, &theme, color, &selected, git_status, &root, cx,
                        )
                    })
                    .unwrap_or_else(|| div().h(ui::row_height(cx, ROW_HEIGHT)).into_any_element()),
                Some(explorer::TreeDisplayRow::Naming { depth }) => {
                    self.render_naming_row(*depth, cx)
                }
                None => div().h(ui::row_height(cx, ROW_HEIGHT)).into_any_element(),
            })
            .collect()
    }

    /// ツリーの 1 行（従来 render_tree のクロージャ本体を関数化・M10 ファイル操作で入力行と共存させるため）。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_tree_row(
        &self,
        slot: &ProjectSlot,
        index: usize,
        row: &TreeRow,
        theme: &Theme,
        color: Hsla,
        selected: &Option<PathBuf>,
        git_status: &HashMap<PathBuf, StatusKind>,
        root: &Path,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = theme.clone();
        let selected = selected.clone();
        let root = root.to_path_buf();
        let is_local = !slot.worktree.is_remote();
        {
            let path = row.path.clone();
            let is_dir = row.is_dir;
            let is_selected = selected.as_ref() == Some(&row.path);
            // git 色分け: ファイルは自身の状態、フォルダは配下に変更があれば ● を出す。
            let file_status = if is_dir {
                None
            } else {
                git_status.get(&row.path).copied()
            };
            let dir_dirty = is_dir
                && git_status
                    .keys()
                    .any(|changed| changed.starts_with(&row.path));
            let name_color = match file_status {
                Some(status) => Self::git_tint(&theme, status),
                None if is_selected => theme.fg0,
                None => theme.fg1,
            };
            let chevron = if row.is_dir {
                if row.is_expanded {
                    "▾"
                } else {
                    "▸"
                }
            } else {
                ""
            };
            div()
                .id(("tree-row", index))
                .flex()
                // 横スクロール時も選択/hover 背景が幅いっぱいに伸びるよう最低でもビューポート幅。
                // 名前が長ければこの下限を超えて伸び、ツリーの横スクロールで読める。
                .min_w_full()
                .items_center()
                .gap(px(4.))
                .h(ui::row_height(cx, ROW_HEIGHT))
                .pr_2()
                .pl(px(6.0 + row.depth as f32 * INDENT))
                .text_size(px(12.5))
                .text_color(if is_selected { theme.fg0 } else { theme.fg1 })
                .cursor_pointer()
                .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                .when(is_selected, |element| {
                    element.bg(theme.bg3).border_l_2().border_color(color)
                })
                // gitignore 対象は淡く（git 管理外が一目で分かる）。
                .when(row.ignored, |element| element.opacity(0.45))
                // 行はドラッグできる（composer へ @メンション参照 / フォルダ行・余白へ落として移動）。
                .on_drag(
                    DraggedFile {
                        path: row
                            .path
                            .strip_prefix(&root)
                            .unwrap_or(&row.path)
                            .to_string_lossy()
                            .to_string()
                            .into(),
                        source: row.path.clone(),
                        theme: theme.clone(),
                    },
                    |dragged, _offset, _window, cx| cx.new(|_| dragged.clone()),
                )
                // D&D の受け（接続先はアップロードだけ・O37）: フォルダ行 = その中へ（濃い面）・
                // ファイル行 = 同じフォルダへ（Finder のリスト表示と同じ・淡い面）。
                .map(|element| {
                    let drop_dir = if is_dir {
                        row.path.clone()
                    } else {
                        row.path
                            .parent()
                            .map(Path::to_path_buf)
                            .unwrap_or_else(|| root.clone())
                    };
                    Self::drop_into(element, drop_dir, color, is_dir, is_local, cx)
                })
                .child(
                    div()
                        .flex_none()
                        .w(px(9.))
                        .text_size(px(9.))
                        .text_color(theme.fg2)
                        .child(SharedString::from(chevron.to_string())),
                )
                .child(file_icon(&row.name, is_dir, row.is_expanded, &theme))
                .child(
                    // 名前は自然幅＝深い階層でも切らない（従来は flex_1 + overflow_hidden で
                    // インデントに幅を食われると名前が消えていた）。あふれは親の横スクロールで読む。
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .text_color(name_color)
                        .child(row.name.clone()),
                )
                // 名前と右バッジの間の伸縮スペーサ。名前が短い時はバッジを右端へ寄せ、
                // 名前が長い時は 0 に潰れて行が伸びる（横スクロール発火）。
                .child(div().flex_1())
                // git バッジ（ファイル=状態文字・フォルダ=変更あり ●）
                .when_some(file_status, |element, status| {
                    element.child(
                        div()
                            .flex_none()
                            .text_size(px(10.))
                            .text_color(Self::git_tint(&theme, status))
                            .child(Self::git_letter(status)),
                    )
                })
                .when(dir_dirty, |element| {
                    element.child(
                        div()
                            .flex_none()
                            .text_size(px(10.))
                            .text_color(theme.warn)
                            .child("●"),
                    )
                })
                // エージェントが触ったファイル = スレッド色ドット（色リンク・M12-4）。
                .when_some(
                    self.agent_touched.get(&row.path).copied(),
                    |element, color| {
                        element.child(div().flex_none().size(px(7.)).rounded_full().bg(color))
                    },
                )
                // click（押して離す）で開く/開閉。on_mouse_down だと D&D の**つかんだ瞬間**にも
                // 発火してしまう（Finder 風移動の癖になる）。gpui はドラッグが成立（2px）すると
                // クリック合成を破棄するので、on_click ならドラッグ時に誤発火しない。
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if is_dir {
                        // フォルダも押したら選択にする（⌥⌘C でコピーされるのは選択＝最後に押した項目）。
                        this.select_explorer_entry(path.clone());
                        this.toggle_dir(path.clone(), cx);
                    } else {
                        // 1 回クリック = プレビュータブ・ダブルクリック = 既定のアプリ（O26・2026-09-30）。
                        this.click_explorer_file(
                            path.clone(),
                            event.click_count(),
                            is_local,
                            window,
                            cx,
                        );
                        // フォーカスはエディタへ（エクスプローラ枠の click で取り返さない）。
                        cx.stop_propagation();
                    }
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener({
                        let path = row.path.clone();
                        move |this, event: &MouseDownEvent, window, cx| {
                            this.right_click_entry(path.clone(), is_dir, event, window, cx)
                        }
                    }),
                )
                .into_any_element()
        }
    }

    /// アイコングリッド表示（現在フォルダの直下。フォルダはクリックで中に入る・ファイルは開く）。
    pub(crate) fn render_icons(
        &self,
        slot: &ProjectSlot,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = self.theme.clone();
        let root = slot.worktree.root().to_path_buf();
        let color = slot.color;
        let is_local = !slot.worktree.is_remote();
        let dir = slot
            .explorer
            .current_dir
            .clone()
            .unwrap_or_else(|| slot.worktree.root().to_path_buf());
        // controller refresh が事前構築した cache だけを読む。cache miss は空表示で、I/O はしない。
        let entries = slot.listed_dir(&dir);
        let selected = slot.explorer.selected.clone();
        // インライン命名: 新規 = 先頭のセル・名前の変更 = 対象のセルの代わり（`start_naming` が
        // 作る場所へ入ってから始めるので、新規の入力はいつもこのフォルダに出る）。
        let naming = self.explorer_naming(cx);
        let creating_here = naming
            .as_ref()
            .is_some_and(|naming| naming.kind != NamingKind::Rename && naming.parent == dir);
        let renaming = naming
            .as_ref()
            .filter(|naming| naming.kind == NamingKind::Rename)
            .and_then(|naming| naming.target.clone());
        let menu_dir = dir.clone();
        div()
            .flex_1()
            .overflow_hidden()
            .flex()
            .flex_wrap()
            .content_start()
            .gap(px(2.))
            .p(px(6.))
            // 命名の入力のキーはグリッドの外枠で受ける（ツリーと同じ）。
            .when_some(naming.map(|naming| naming.focus), |element, focus| {
                element
                    .track_focus(&focus)
                    .on_key_down(cx.listener(Self::on_naming_key_down))
            })
            // 余白の右クリック = 現在フォルダのメニュー（セルの右クリックはセルの側で止まる）。
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.right_click_background(menu_dir.clone(), event, window, cx)
                }),
            )
            // D&D の受け（Finder 風・接続先はアップロード）: セルの外（余白）へ落とす = 現在フォルダへ。
            .map(|element| Self::drop_into(element, dir.clone(), color, false, is_local, cx))
            .when(creating_here, |element| {
                element.child(self.render_naming_cell(None, cx))
            })
            .children(entries.into_iter().enumerate().map(|(index, entry)| {
                if renaming.as_ref() == Some(&entry.path) {
                    return self.render_naming_cell(Some(entry.is_dir), cx);
                }
                let is_dir = entry.is_dir;
                let is_ignored = entry.ignored;
                let path = entry.path.clone();
                let is_selected = selected.as_ref() == Some(&entry.path);
                div()
                    .id(("icon-cell", index))
                    // ドラッグできる（composer へ @メンション / フォルダセルへ落として移動）。
                    .on_drag(
                        DraggedFile {
                            path: entry
                                .path
                                .strip_prefix(&root)
                                .unwrap_or(&entry.path)
                                .to_string_lossy()
                                .to_string()
                                .into(),
                            source: entry.path.clone(),
                            theme: theme.clone(),
                        },
                        |dragged, _offset, _window, cx| cx.new(|_| dragged.clone()),
                    )
                    // フォルダセル = その中へ（濃い面）。ファイルセルは背景（現在フォルダ）に任せる。
                    .when(is_dir, |element| {
                        Self::drop_into(element, entry.path.clone(), color, true, is_local, cx)
                    })
                    .w(px(84.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.))
                    .px(px(4.))
                    .py(px(8.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.bg3))
                    .when(is_selected, |element| element.bg(theme.bg3))
                    .when(is_ignored, |element| element.opacity(0.45))
                    // 大きめアイコン（グリッド用に 2 倍スケール）
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .h(px(30.))
                            .child(icon_large(&entry.name, is_dir, &theme)),
                    )
                    .child(
                        div()
                            .max_w_full()
                            .text_size(px(11.))
                            .text_color(theme.fg1)
                            .text_center()
                            .overflow_hidden()
                            .child(SharedString::from(entry.name.clone())),
                    )
                    // click で開く/中に入る（on_click = ドラッグ成立時は発火しない・ツリーと同じ理由）。
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if is_dir {
                            this.enter_dir(path.clone(), cx);
                        } else {
                            this.click_explorer_file(
                                path.clone(),
                                event.click_count(),
                                is_local,
                                window,
                                cx,
                            );
                            cx.stop_propagation(); // フォーカスはエディタへ
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener({
                            let path = entry.path.clone();
                            move |this, event: &MouseDownEvent, window, cx| {
                                this.right_click_entry(path.clone(), is_dir, event, window, cx)
                            }
                        }),
                    )
                    .into_any_element()
            }))
            .into_any_element()
    }

    /// アイコン表示のインライン命名のセル（`is_dir` = 名前を変える項目がフォルダか。新規は `None`
    /// で、作る物から決める）。アイコンは打っている名前から引く（`.rs` まで打てば Rust の形になる）。
    fn render_naming_cell(&self, is_dir: Option<bool>, cx: &App) -> gpui::AnyElement {
        let Some(naming) = self.explorer_naming(cx) else {
            return div().into_any_element();
        };
        let is_dir = is_dir.unwrap_or(naming.kind == NamingKind::NewDir);
        div()
            .w(px(84.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .px(px(4.))
            .py(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(30.))
                    .child(icon_large(&naming.value, is_dir, &self.theme)),
            )
            .child(self.render_naming_field(&naming.value).w_full())
            .into_any_element()
    }

    /// Finder のカラム表示（Miller columns）。ルート→現在フォルダの各段をカラムで並べる。
    pub(crate) fn render_columns(
        &self,
        slot: &ProjectSlot,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = self.theme.clone();
        let root = slot.worktree.root().to_path_buf();
        let current = slot
            .explorer
            .current_dir
            .clone()
            .unwrap_or_else(|| root.clone());
        // ルート → current の連鎖（各段がカラムになる）。
        let mut chain: Vec<PathBuf> = Vec::new();
        let mut walk = current.as_path();
        loop {
            chain.push(walk.to_path_buf());
            if walk == root {
                break;
            }
            match walk.parent() {
                Some(parent) if parent.starts_with(&root) || parent == root => walk = parent,
                _ => break,
            }
        }
        chain.reverse();
        // 460px に収まるよう末尾 3 段（＝現在フォルダ + 親 2 つ）だけ見せる。
        let visible_start = chain.len().saturating_sub(3);
        // インライン命名: 新規 = 作る段の先頭の行・名前の変更 = 対象の行の代わり（`start_naming` が
        // 作る場所へ入ってから始めるので、新規の入力はいつも最後の段に出る）。
        let naming = self.explorer_naming(cx);
        let renaming = naming
            .as_ref()
            .filter(|naming| naming.kind == NamingKind::Rename)
            .and_then(|naming| naming.target.clone());
        let creating_in = naming
            .as_ref()
            .filter(|naming| naming.kind != NamingKind::Rename)
            .map(|naming| naming.parent.clone());

        div()
            .flex_1()
            .flex()
            .overflow_hidden()
            // 命名の入力のキーはカラム全体の外枠で受ける（ツリーと同じ）。
            .when_some(naming.map(|naming| naming.focus), |element, focus| {
                element
                    .track_focus(&focus)
                    .on_key_down(cx.listener(Self::on_naming_key_down))
            })
            // 段より右の余白の右クリック = 現在フォルダのメニュー（段の中は段の側で受ける）。
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let current = current.clone();
                    move |this, event: &MouseDownEvent, window, cx| {
                        this.right_click_background(current.clone(), event, window, cx)
                    }
                }),
            )
            .children(
                chain
                    .iter()
                    .enumerate()
                    .skip(visible_start)
                    .map(|(column_index, dir)| {
                        // controller refresh が事前構築した cache だけを読む。cache miss は空表示で、I/O はしない。
                        let entries = slot.listed_dir(dir);
                        // このカラムで選択中（＝連鎖の次の段）のパス。
                        let selected_child = chain.get(column_index + 1).cloned();
                        let is_local = !slot.worktree.is_remote();
                        let color = slot.color;
                        let menu_dir = dir.clone();
                        div()
                            .w(px(150.))
                            .flex_none()
                            .h_full()
                            .overflow_hidden()
                            .border_r_1()
                            .border_color(theme.border)
                            // 余白の右クリック = この段のフォルダのメニュー（行の右クリックは行の側で止まる）。
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                    this.right_click_background(menu_dir.clone(), event, window, cx)
                                }),
                            )
                            // D&D の受け（Finder 風・接続先はアップロード）: 行の外（カラム余白）へ落とす = この段のフォルダへ。
                            .map(|element| {
                                Self::drop_into(element, dir.clone(), color, false, is_local, cx)
                            })
                            .when(creating_in.as_ref() == Some(dir), |element| {
                                element.child(self.render_naming_row(0, cx))
                            })
                            .children(entries.into_iter().enumerate().map(|(row_index, entry)| {
                                if renaming.as_ref() == Some(&entry.path) {
                                    return self.render_naming_row(0, cx);
                                }
                                let is_dir = entry.is_dir;
                                let is_ignored = entry.ignored;
                                let path = entry.path.clone();
                                let on_path = selected_child.as_ref() == Some(&entry.path);
                                div()
                                    .id(("col", column_index * 1000 + row_index))
                                    // ドラッグできる（composer へ @メンション / フォルダ行へ落として移動）。
                                    .on_drag(
                                        DraggedFile {
                                            path: entry
                                                .path
                                                .strip_prefix(&root)
                                                .unwrap_or(&entry.path)
                                                .to_string_lossy()
                                                .to_string()
                                                .into(),
                                            source: entry.path.clone(),
                                            theme: theme.clone(),
                                        },
                                        |dragged, _offset, _window, cx| cx.new(|_| dragged.clone()),
                                    )
                                    // フォルダ行 = その中へ（濃い面）。ファイル行はカラム背景（この段）に任せる。
                                    .when(is_dir, |element| {
                                        Self::drop_into(
                                            element,
                                            entry.path.clone(),
                                            color,
                                            true,
                                            is_local,
                                            cx,
                                        )
                                    })
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .h(ui::row_height(cx, ROW_HEIGHT))
                                    .px(px(7.))
                                    .text_size(px(12.))
                                    .text_color(if on_path { theme.fg0 } else { theme.fg1 })
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                                    .when(on_path, |element| element.bg(theme.bg3))
                                    .when(is_ignored, |element| element.opacity(0.45))
                                    .child(file_icon(
                                        &entry.name,
                                        is_dir,
                                        is_dir && on_path,
                                        &theme,
                                    ))
                                    .child(
                                        div()
                                            .flex_1()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .child(SharedString::from(entry.name.clone())),
                                    )
                                    // フォルダは中に入る合図の ›
                                    .when(is_dir, |element| {
                                        element.child(
                                            div()
                                                .flex_none()
                                                .text_size(px(9.))
                                                .text_color(theme.fg2)
                                                .child("›"),
                                        )
                                    })
                                    // click で開く/中に入る（on_click = ドラッグ成立時は発火しない・ツリーと同じ理由）。
                                    .on_click(cx.listener(
                                        move |this, event: &ClickEvent, window, cx| {
                                            if is_dir {
                                                this.enter_dir(path.clone(), cx);
                                            } else {
                                                this.click_explorer_file(
                                                    path.clone(),
                                                    event.click_count(),
                                                    is_local,
                                                    window,
                                                    cx,
                                                );
                                                cx.stop_propagation(); // フォーカスはエディタへ
                                            }
                                        },
                                    ))
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener({
                                            let path = entry.path.clone();
                                            move |this, event: &MouseDownEvent, window, cx| {
                                                this.right_click_entry(
                                                    path.clone(),
                                                    is_dir,
                                                    event,
                                                    window,
                                                    cx,
                                                )
                                            }
                                        }),
                                    )
                                    .into_any_element()
                            }))
                    }),
            )
            .into_any_element()
    }

    /// エクスプローラ上部のブレッドクラム。左の **⤴** で 1 段上へ（プロジェクトルートより上＝
    /// 隣のリポジトリへも辿れる。M5 受入）。プロジェクト配下では「プロジェクト名 → 各段」を、
    /// ルート外では「⌂プロジェクト（戻る） → 末尾数段」を出す。各段クリックでそのフォルダへ。
    pub(crate) fn render_explorer_header(
        &self,
        slot: &ProjectSlot,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme.clone();
        let accent = slot.color;
        let root = slot.worktree.root().to_path_buf();
        let current = slot
            .explorer
            .current_dir
            .clone()
            .unwrap_or_else(|| root.clone());
        let in_project = current.starts_with(&root);

        let mut header = div()
            .flex()
            .items_center()
            .gap(px(1.))
            .h(px(28.))
            .px(px(6.))
            .flex_none()
            .text_size(px(11.))
            .text_color(theme.fg2)
            .overflow_hidden()
            .border_b_1()
            .border_color(theme.border);

        // 「上へ」= current の親へ（ルート直上へ出れば enter_dir が Finder カラムへ自動切替）。
        if let Some(parent) = current.parent().map(Path::to_path_buf) {
            header = header.child(
                div()
                    .id("crumb-up")
                    .flex_none()
                    .px(px(3.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                    .child("⤴")
                    .tooltip(Tooltip::text(i18n::t!("explorer.up_folder"), theme.clone()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _window, cx| this.enter_dir(parent.clone(), cx)),
                    ),
            );
        }

        if in_project {
            // プロジェクト名（アクセント色・クリックでルートへ）→ 配下の各段。
            let root_for_click = root.clone();
            header = header.child(
                div()
                    .id(("crumb", 0usize))
                    .px(px(3.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .text_color(accent)
                    .font_weight(FontWeight::SEMIBOLD)
                    .hover(|style| style.bg(theme.bg3))
                    .child(slot.name.clone())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _window, cx| {
                            this.enter_dir(root_for_click.clone(), cx)
                        }),
                    ),
            );
            if let Ok(relative) = current.strip_prefix(&root) {
                let segments: Vec<_> = relative.components().collect();
                let last = segments.len().saturating_sub(1);
                let mut accumulated = root.clone();
                for (index, segment) in segments.into_iter().enumerate() {
                    accumulated = accumulated.join(segment.as_os_str());
                    let is_current = index == last;
                    let label = segment.as_os_str().to_string_lossy().to_string();
                    let path = accumulated.clone();
                    header = header
                        .child(div().px(px(1.)).text_color(theme.fg2).child("›"))
                        .child(
                            div()
                                .id(("crumb", index + 1))
                                .px(px(3.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .when(is_current, |element| {
                                    element
                                        .text_color(theme.fg0)
                                        .font_weight(FontWeight::SEMIBOLD)
                                })
                                .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                                .child(SharedString::from(label))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _window, cx| {
                                        this.enter_dir(path.clone(), cx)
                                    }),
                                ),
                        );
                }
            }
        } else {
            // ルート外ブラウズ: ⌂プロジェクト（戻る）+ current までの末尾最大 3 段。
            let root_for_click = root.clone();
            header = header.child(
                div()
                    .id("crumb-home")
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .px(px(4.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .text_color(accent)
                    .font_weight(FontWeight::SEMIBOLD)
                    .hover(|style| style.bg(theme.bg3))
                    .child("⌂")
                    .child(slot.name.clone())
                    .tooltip(Tooltip::text(
                        i18n::t!("explorer.back_to_project"),
                        theme.clone(),
                    ))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _window, cx| {
                            this.enter_dir(root_for_click.clone(), cx)
                        }),
                    ),
            );
            let mut chain: Vec<PathBuf> = Vec::new();
            let mut walk = Some(current.as_path());
            while let Some(path) = walk {
                chain.push(path.to_path_buf());
                walk = path.parent();
                if chain.len() >= 3 {
                    break;
                }
            }
            chain.reverse();
            let last = chain.len().saturating_sub(1);
            for (index, path) in chain.into_iter().enumerate() {
                let is_current = index == last;
                let label = path
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.display().to_string());
                header = header
                    .child(div().px(px(1.)).text_color(theme.fg2).child("›"))
                    .child(
                        div()
                            .id(("crumb-out", index))
                            .px(px(3.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .cursor_pointer()
                            .when(is_current, |element| {
                                element
                                    .text_color(theme.fg0)
                                    .font_weight(FontWeight::SEMIBOLD)
                            })
                            .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                            .child(SharedString::from(label))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _window, cx| {
                                    this.enter_dir(path.clone(), cx)
                                }),
                            ),
                    );
            }
        }
        // 手動更新（本人要望・2026-09-03）: 監視が取りこぼしたとき（エージェントが作ったファイル等）に
        // ツリーと git 色を読み直す口。リアルタイム追従は要らないが、明示的に更新できる必要がある。
        header.child(div().flex_1()).child(
            div()
                .id("explorer-refresh")
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(px(20.))
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                // GPUI の SVG は親の text_color を継承しない。
                .child(
                    svg()
                        .path("icons/refresh-cw.svg")
                        .size(px(12.))
                        .flex_none()
                        .text_color(theme.fg2),
                )
                .tooltip(Tooltip::text(
                    i18n::t!("explorer.refresh_tip"),
                    theme.clone(),
                ))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _window, cx| this.refresh_explorer(cx)),
                ),
        )
    }

    /// エクスプローラ下部の表示モード切替（ツリー / カラム / アイコン）。
    pub(crate) fn render_explorer_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.clone();
        let current = self.explorer_mode(cx);
        // アイコンは Lucide SVG。svg は親の text_color を継承しない（自分の style.text.color のみ参照）
        // ため、色は svg へ直接指定。ホバー時の明るさ変化は group_hover で id 単位に効かせる。
        let button = |view: ExplorerView, id: &'static str, icon: &'static str, tip: String| {
            let active = current == view;
            let icon_color = if active { theme.fg0 } else { theme.fg2 };
            div()
                .id(id)
                .group(id)
                .flex()
                .items_center()
                .justify_center()
                .size(px(24.))
                .rounded(px(5.))
                .cursor_pointer()
                .when(active, |element| element.bg(theme.bg3))
                .hover(|style| style.bg(theme.bg3))
                .child(
                    svg()
                        .path(icon)
                        .size(px(15.))
                        .text_color(icon_color)
                        .group_hover(id, |style| style.text_color(theme.fg0)),
                )
                .tooltip(Tooltip::text(tip, theme.clone()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _window, cx| this.set_explorer_view(view, cx)),
                )
        };
        div()
            .flex()
            .items_center()
            .gap(px(2.))
            .h(px(30.))
            .px(px(6.))
            .flex_none()
            .border_t_1()
            .border_color(theme.border)
            .child(button(
                ExplorerView::Tree,
                "view-tree",
                "icons/list.svg",
                i18n::t!("explorer.view_tree"),
            ))
            .child(button(
                ExplorerView::Columns,
                "view-columns",
                "icons/columns-3.svg",
                // Windows のエクスプローラーにカラム表示は無いので「Finder 風」と添えない。
                i18n::t!(if cfg!(target_os = "windows") {
                    "explorer.view_columns_windows"
                } else {
                    "explorer.view_columns"
                }),
            ))
            .child(button(
                ExplorerView::Icons,
                "view-icons",
                "icons/layout-grid.svg",
                i18n::t!("explorer.view_icons"),
            ))
    }

    /// エクスプローラの右クリックメニュー（開いていれば）。フォルダ=新規ウィンドウで開く 等。
    /// 背後に透明バックドロップを敷き、外側クリックで閉じる。
    pub(crate) fn render_explorer_context_menu(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let menu = self.explorer_context_menu(cx)?;
        let (bg2, bg3, border, fg1, fg0) = (
            self.theme.bg2,
            self.theme.bg3,
            self.theme.border,
            self.theme.fg1,
            self.theme.fg0,
        );
        let path = menu.path.clone();
        let is_dir = menu.is_dir;
        let position = menu.position;

        let item = move |id: &'static str, label: String| {
            div()
                .id(id)
                .debug_selector(move || id.to_string())
                .flex()
                .items_center()
                .px(px(9.))
                .py(px(5.))
                .rounded(px(5.))
                .text_size(px(12.))
                .text_color(fg1)
                .cursor_pointer()
                .hover(move |style| style.bg(bg3).text_color(fg0))
                .child(label)
        };

        let mut menu_box = div()
            .w(px(210.))
            .bg(bg2)
            .border_1()
            .border_color(border)
            .rounded(px(8.))
            .p(px(4.))
            .shadow(vec![gpui::BoxShadow::new(
                px(0.),
                px(6.),
                gpui::hsla(0., 0., 0., 0.4),
            )
            .blur_radius(px(16.))]);

        let is_local = self
            .active_slot()
            .map(|slot| slot.remote_host.is_none())
            .unwrap_or(false);
        // ── 余白の右クリック（2026-10-05 本人要望）: そのフォルダの中への操作だけを並べる。名前の変更・
        // 複製・ゴミ箱・ダウンロードのような項目そのものへの操作は出さない（ツリーの余白 = ルートなので、
        // プロジェクトごと消す入口を余白に置かない）。
        if menu.background {
            if is_local {
                for (id, label, kind) in [
                    (
                        "ctx-new-file",
                        i18n::t!("explorer.ctx_new_file"),
                        NamingKind::NewFile,
                    ),
                    (
                        "ctx-new-dir",
                        i18n::t!("explorer.ctx_new_dir"),
                        NamingKind::NewDir,
                    ),
                ] {
                    let base = path.clone();
                    menu_box = menu_box.child(item(id, label).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.start_naming(kind, base.clone(), true, window, cx)
                        }),
                    ));
                }
                let reveal_path = path.clone();
                menu_box = menu_box.child(
                    item("ctx-reveal", i18n::t!(project::REVEAL_LABEL_KEY)).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _window, cx| {
                            this.reveal_in_finder(&reveal_path, cx)
                        }),
                    ),
                );
            }
            let in_project = self
                .active_worktree()
                .is_some_and(|worktree| path.starts_with(worktree.root()));
            if in_project {
                let search_path = path.clone();
                menu_box = menu_box.child(
                    item("ctx-search-folder", i18n::t!("explorer.ctx_search_folder"))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                this.open_folder_search(search_path.clone(), window, cx)
                            }),
                        ),
                );
            }
            if !is_local {
                let upload_dir = path.clone();
                menu_box = menu_box.child(
                    item("ctx-upload", i18n::t!("explorer.ctx_upload_into")).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _window, cx| {
                            this.upload_via_dialog(upload_dir.clone(), cx)
                        }),
                    ),
                );
            }
            let copy_path = path.clone();
            menu_box = menu_box.child(
                item("ctx-copy", i18n::t!("explorer.ctx_copy_path")).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _window, cx| this.copy_path(&copy_path, cx)),
                ),
            );
            return Some(self.explorer_menu_backdrop(menu_box, position, cx));
        }
        if is_dir {
            // 「ここをプロジェクトとして開く」= 現在のレールに再ルート（remote は同じ接続を再利用）。
            // browse（home 接続）で辿ったフォルダを「開く」の主導線。新窓は下の項目で明示。
            let here_path = path.clone();
            menu_box = menu_box.child(
                item("ctx-open-here", i18n::t!("explorer.ctx_open_here")).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _window, cx| {
                        this.open_dir_in_rail(here_path.clone(), cx)
                    }),
                ),
            );
            let open_path = path.clone();
            menu_box = menu_box.child(
                item("ctx-open-window", i18n::t!("explorer.ctx_open_window")).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _window, cx| {
                        this.open_folder_as_window(open_path.clone(), cx)
                    }),
                ),
            );
            // フォルダ内を検索（D18）: プロジェクトの中のフォルダだけ（検索は root 配下を走る。
            // root の外へ辿った「フォルダブラウズ」では出さない）。
            let in_project = self
                .active_worktree()
                .is_some_and(|worktree| path.starts_with(worktree.root()));
            if in_project {
                let search_path = path.clone();
                menu_box = menu_box.child(
                    item("ctx-search-folder", i18n::t!("explorer.ctx_search_folder"))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                this.open_folder_search(search_path.clone(), window, cx)
                            }),
                        ),
                );
            }
        } else {
            let open_path = path.clone();
            menu_box = menu_box.child(
                item("ctx-open", i18n::t!("explorer.ctx_open")).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.open_file(open_path.clone(), window, cx);
                        this.hide_context_menu(cx);
                    }),
                ),
            );
            // HTML は内蔵の配信で Web タブにも開ける（Design Mode が使える・手元のファイルだけ）。
            if is_local
                && !self.chat_mode()
                && lang::language_for_path(&path) == Some(lang::LanguageId::Html)
            {
                let web_path = path.clone();
                menu_box = menu_box.child(
                    item("ctx-open-web-tab", i18n::t!("explorer.ctx_open_web_tab")).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.hide_context_menu(cx);
                            this.open_static_web_tab(web_path.clone(), window, cx);
                        }),
                    ),
                );
            }
        }
        // ── git（D16）: 変更のあるファイルだけ。ステージは remote でも効く（git は host 側で動く）。
        // 破棄は取り消せないので確認を挟む。未追跡・add しただけのファイルは git に戻す先が無く
        // ゴミ箱へ入れる（local のみ）ので、remote では HEAD へ戻せるもの（変更・削除）だけに出す。
        // 競合中のファイルは破棄を出さない（どちらを残すかは人が決める・ステージ = 解決済みの印）。
        let change = if is_dir {
            None
        } else {
            self.repository.status.get(&path).copied()
        };
        if let Some(status) = change {
            let stage_path = path.clone();
            menu_box = menu_box.child(
                item("ctx-stage", i18n::t!("explorer.ctx_stage")).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _window, cx| {
                        this.stage_from_explorer(stage_path.clone(), cx)
                    }),
                ),
            );
            let discardable = match status {
                StatusKind::Conflicted => false,
                StatusKind::Modified | StatusKind::Deleted => true,
                StatusKind::Added | StatusKind::Untracked => is_local,
            };
            if discardable {
                let discard_path = path.clone();
                menu_box = menu_box.child(
                    item("ctx-discard", i18n::t!("explorer.ctx_discard")).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _window, cx| {
                            this.ask_discard(discard_path.clone(), status, cx)
                        }),
                    ),
                );
            }
        }
        // ── 既定アプリで開く / Finder で表示（ローカルのみ・シングルクリックで代替できない操作） ──
        if is_local {
            let open_path = path.clone();
            menu_box = menu_box.child(
                item("ctx-open-default", i18n::t!("explorer.ctx_open_default")).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _window, cx| {
                        this.open_with_default_app(&open_path, cx)
                    }),
                ),
            );
            let reveal_path = path.clone();
            menu_box = menu_box.child(
                item("ctx-reveal", i18n::t!(project::REVEAL_LABEL_KEY)).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _window, cx| {
                        this.reveal_in_finder(&reveal_path, cx)
                    }),
                ),
            );
        }
        // ── 接続先とのファイルの受け渡し（O37・remote のみ）: 手元へ保存 / 手元から送る。
        // 送る先はフォルダならその中・ファイルなら同じフォルダ（ルート直下へはファイルの行から）。
        if !is_local {
            let download_path = path.clone();
            menu_box = menu_box.child(
                item("ctx-download", i18n::t!("explorer.ctx_download")).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _window, cx| {
                        this.download_entry(download_path.clone(), cx)
                    }),
                ),
            );
            let (upload_dir, label) = if is_dir {
                (Some(path.clone()), i18n::t!("explorer.ctx_upload_into"))
            } else {
                (
                    path.parent().map(Path::to_path_buf),
                    i18n::t!("explorer.ctx_upload_beside"),
                )
            };
            if let Some(upload_dir) = upload_dir {
                menu_box = menu_box.child(item("ctx-upload", label).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _window, cx| {
                        this.upload_via_dialog(upload_dir.clone(), cx)
                    }),
                ));
            }
        }
        // ── ファイル操作（M10・local のみ） ──
        if is_local {
            let base = path.clone();
            menu_box = menu_box.child(
                item("ctx-new-file", i18n::t!("explorer.ctx_new_file")).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.start_naming(NamingKind::NewFile, base.clone(), is_dir, window, cx)
                    }),
                ),
            );
            let base = path.clone();
            menu_box = menu_box.child(
                item("ctx-new-dir", i18n::t!("explorer.ctx_new_dir")).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.start_naming(NamingKind::NewDir, base.clone(), is_dir, window, cx)
                    }),
                ),
            );
            let base = path.clone();
            menu_box = menu_box.child(
                item("ctx-rename", i18n::t!("explorer.ctx_rename")).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.start_naming(NamingKind::Rename, base.clone(), is_dir, window, cx)
                    }),
                ),
            );
            let base = path.clone();
            menu_box = menu_box.child(
                item("ctx-duplicate", i18n::t!("explorer.ctx_duplicate")).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _window, cx| this.duplicate_entry(base.clone(), cx)),
                ),
            );
            let base = path.clone();
            menu_box = menu_box.child(
                item("ctx-trash", i18n::t!("explorer.ctx_trash")).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.trash_entry(base.clone(), window, cx)
                    }),
                ),
            );
        }
        let copy_path = path.clone();
        menu_box = menu_box.child(
            item("ctx-copy", i18n::t!("explorer.ctx_copy_path")).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _window, cx| this.copy_path(&copy_path, cx)),
            ),
        );

        Some(self.explorer_menu_backdrop(menu_box, position, cx))
    }

    /// 右クリックメニューを押した位置（窓座標）に出し、透明バックドロップに載せる（外側クリックで
    /// 閉じる）。メニューはその子（最前面）。
    fn explorer_menu_backdrop(
        &self,
        menu_box: gpui::Div,
        position: Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _window, cx| this.hide_context_menu(cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _window, cx| this.hide_context_menu(cx)),
            )
            .child(
                // 窓の下端・右端で切れないよう押し戻す（余白は下の方を押すことが多い・端末のメニューと同じ）。
                gpui::anchored()
                    .position(position)
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        // メニューの中の押下は下（エクスプローラ・行）へ通さない。通すと、項目を押したのと
                        // 同じ押下でドックがフォーカスを取り返し、「新規フォルダ」等の入力欄へ打った文字が
                        // 入らない（下の行の click も走る）。項目を押した後に閉じるのはメニュー自身。
                        menu_box.occlude().on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _window, cx| this.hide_context_menu(cx)),
                        ),
                    ),
            )
            .into_any_element()
    }

    /// 「変更を破棄」の確認（D16）。取り消せない操作なので押した後に一度だけ聞く。
    /// 既定の強調は安全側（キャンセル）に置く＝勢いで押しても消えない。
    pub(crate) fn render_explorer_discard_confirm(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let confirm = self.explorer.read(cx).discard_confirm()?;
        let theme = self.theme.clone();
        let name = confirm
            .path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| confirm.path.display().to_string());
        let relative = self
            .active_worktree()
            .and_then(|worktree| confirm.path.strip_prefix(worktree.root()).ok())
            .map(|relative| relative.display().to_string())
            .unwrap_or_else(|| confirm.path.display().to_string());
        let body = match confirm.status {
            StatusKind::Untracked | StatusKind::Added => {
                i18n::t!("explorer.discard_body_untracked", "key" => keymap_core::keystroke_label("cmd-z"))
            }
            _ => i18n::t!("explorer.discard_body"),
        };
        let button = |element_id: &'static str, label: String, primary: bool| {
            div()
                .id(element_id)
                .px(px(12.))
                .py(px(5.))
                .rounded(px(6.))
                .border_1()
                .border_color(if primary { theme.fg2 } else { theme.border })
                .when(primary, |element| element.bg(theme.bg3))
                .text_size(px(12.))
                .text_color(if primary { theme.fg0 } else { theme.fg1 })
                .cursor_pointer()
                .hover(|style| style.bg(theme.bg3).text_color(theme.fg0))
                .child(label)
        };
        let dialog = div()
            .w(px(440.))
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .bg(theme.bg2)
            .border_1()
            .border_color(theme.border)
            .rounded(px(10.))
            .shadow(vec![gpui::BoxShadow::new(
                px(0.),
                px(12.),
                gpui::hsla(0., 0., 0., 0.5),
            )
            .blur_radius(px(32.))])
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg0)
                    .child(SharedString::from(
                        i18n::t!("explorer.discard_title", "name" => name),
                    )),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.fg1)
                    .child(SharedString::from(body)),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .font_family(ui::code_font(cx))
                    .text_color(theme.fg2)
                    .child(SharedString::from(relative)),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(6.))
                    .pt(px(4.))
                    .child(
                        button(
                            "explorer-discard-confirm",
                            i18n::t!("explorer.discard_confirm"),
                            false,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| this.confirm_discard(window, cx)),
                        ),
                    )
                    .child(
                        button(
                            "explorer-discard-cancel",
                            i18n::t!("explorer.discard_cancel"),
                            true,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _window, cx| this.cancel_discard(cx)),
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
                .items_start()
                .justify_center()
                .pt(px(140.))
                .bg(gpui::hsla(0., 0., 0., 0.4))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _window, cx| this.cancel_discard(cx)),
                )
                .child(dialog)
                .into_any_element(),
        )
    }

    // プロジェクト横断検索パネル（オーバーレイ・⌘⇧F）。ファイル別に結果をまとめ、クリック/Enter でジャンプ。
    pub(crate) fn render_search_panel(&self, _cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        self.search_panel
            .as_ref()
            .map(|panel| panel.clone().into_any_element())
    }

    // hot exit の復元/破棄バー（起動時に前回の未保存スナップショットが見つかったとき・M10）。
}
