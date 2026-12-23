//! worktree 削除の確認ダイアログ（2026-07-27・ユーザー要望）。
//!
//! **設計の芯**: 「本当に消しますか？」は情報がゼロなので出す価値が薄い。出すべきなのは
//! **何を失うか**（未コミットの変更 / どこにも残らないコミット）で、それは git に聞けば分かる。
//! なので確認は「実際の損失を数えて見せる」形にし、二段クリック（もう一度で削除）は廃止した。
//!
//! **出したダイアログは人間が閉じるまで閉じない**。出すかどうかは出す前に決める:
//! - 確認オン（既定）: ダイアログを出し、消すのは「削除する」だけ。集計中は押せない。
//! - 確認オフ（「次回から確認しない」= 設定 `confirm_worktree_delete = false`）: ダイアログを出さずに
//!   先に数える。0/0（取り返しがつく）なら数え終わってから消し、トーストで「確認なしで消した・設定で
//!   戻せる」と言う。失うものがあればオフでもダイアログを出し、あとは確認オンと同じ。
//!   未コミットの変更は reflog でも戻せないので、1 個のチェックボックスで無音化できるようにはしない。
//! - 設定画面（動作とエディタ）の「worktree を削除する前に確認する」でいつでも戻せる。

use crate::workspace::*;

/// 確認ダイアログの状態。`stakes` が `None` の間は「調べています…」を出す（git 呼び出しは背景）。
pub(crate) struct WorktreeDeleteConfirm {
    /// 対象のレール index。
    pub(crate) index: usize,
    /// ブランチごと消すか（メニューのどちらから来たか）。
    pub(crate) also_branch: bool,
    pub(crate) name: SharedString,
    pub(crate) path: SharedString,
    pub(crate) branch: Option<SharedString>,
    /// git に聞いた「失うもの」。`None` = 集計中。
    pub(crate) stakes: Option<WorktreeStakes>,
    /// 「次回から確認しない」のチェック状態（確定＝「削除する」を押した時に settings へ書く）。
    pub(crate) skip_next: bool,
}

/// 消したら失うもの。0/0 なら **同じブランチから作り直せる**＝取り返しがつく。
#[derive(Clone, Copy, Default)]
pub(crate) struct WorktreeStakes {
    /// 未コミットの変更ファイル数（**git にも残らない** = 最も重い損失）。
    pub(crate) dirty_files: usize,
    /// 統合先に取り込まれていないコミット数（`None` = 比較先が無く数えられなかった）。
    pub(crate) unmerged_commits: Option<usize>,
}

impl WorktreeStakes {
    /// 何も失わない（clean かつ未統合コミット 0）。確認オフで確認を飛ばせるのはこの時だけ。
    pub(crate) fn is_recoverable(self) -> bool {
        self.dirty_files == 0 && self.unmerged_commits == Some(0)
    }
}

impl Workspace {
    /// 削除メニューの入口。背景で**失うものを数え**、数え終わるまでは決して消さない。
    /// 確認オン: ダイアログを先に出して数えた結果を入れる（消すのは「削除する」だけ）。
    /// 確認オフ: ダイアログを出さずに数え、0/0 なら消してトーストで知らせ、失うものがあればダイアログを出す。
    pub(crate) fn request_worktree_delete(
        &mut self,
        index: usize,
        also_branch: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.overlays.rail_menu = None;
        self.chrome.fleet_cell_menu = None;
        let Some(slot) = self.project_sessions.projects.get(index) else {
            return;
        };
        // 最後の 1 枚は削除自体を断る（従来どおり）。ダイアログを出す前にここで弾く。
        if self.project_sessions.projects.len() <= 1 {
            let accent = self.accent();
            self.push_toast(
                SharedString::from(i18n::t!("rail.cannot_remove_last")),
                accent,
                cx,
            );
            return;
        }
        let host = slot.worktree.host().clone();
        let root = slot.worktree.root().to_path_buf();
        let branch = slot
            .branch
            .clone()
            .or_else(|| slot.worktree_branch.clone())
            .filter(|branch| !branch.is_empty());
        let confirm = WorktreeDeleteConfirm {
            index,
            also_branch,
            name: slot.task_space.title.clone(),
            path: SharedString::from(root.display().to_string()),
            branch: branch.clone().map(SharedString::from),
            stakes: None,
            skip_next: false,
        };
        // 出すかどうかは**出す前に**決める（出したダイアログを背景の結果で閉じない）。
        let ask_first = settings::get(cx).confirm_worktree_delete;
        // 確認オフなら、数え終わるまでダイアログの中身を手元に持っておく。
        let mut unconfirmed = Some(confirm);
        if ask_first {
            self.overlays.worktree_delete = unconfirmed.take();
            cx.notify();
        }

        // 比較先 = 同じリポジトリの IntegrationSpace のブランチ（無ければ main / master を試す）。
        let base_candidates: Vec<String> = self
            .project_sessions
            .projects
            .iter()
            .find(|other| {
                other.task_space.repository_id == slot.task_space.repository_id
                    && other.task_space.is_integration()
            })
            .and_then(|integration| integration.branch.clone())
            .into_iter()
            .chain(["main".to_string(), "master".to_string()])
            .collect();
        let Some(handle) = window.window_handle().downcast::<Workspace>() else {
            return;
        };
        let counted_root = root.clone();
        cx.spawn(async move |_workspace, cx| {
            let stakes = cx
                .background_executor()
                .spawn(async move {
                    let dirty_files = project::git_status_on(host.as_ref(), &root).len();
                    // 先に解決できた base で数える（消えたブランチ名を持っていることがある）。
                    let unmerged_commits = base_candidates.iter().find_map(|base| {
                        project::git_unmerged_count_on(host.as_ref(), &root, base)
                    });
                    WorktreeStakes {
                        dirty_files,
                        unmerged_commits,
                    }
                })
                .await;
            handle
                .update(cx, |workspace, window, cx| {
                    if let Some(confirm) = unconfirmed.take() {
                        workspace.finish_unconfirmed_worktree_delete(
                            confirm,
                            stakes,
                            &counted_root,
                            window,
                            cx,
                        );
                        return;
                    }
                    let Some(confirm) = workspace.overlays.worktree_delete.as_mut() else {
                        return; // 集計中に閉じられた
                    };
                    if confirm.index != index {
                        return; // 別の対象に切り替わった
                    }
                    // 数えた結果を見せるだけ。0/0 でも消さない（確定は人間がボタンで行う）。
                    confirm.stakes = Some(stakes);
                    cx.notify();
                })
                .ok();
        })
        .detach();
    }

    /// 確認オフの集計後。取り返しがつく（0/0）ときだけ確認なしで消し、そう知らせる。
    /// 失うものがあれば、オフでもダイアログを出す（数えた結果入り・消すのは「削除する」だけ）。
    fn finish_unconfirmed_worktree_delete(
        &mut self,
        mut confirm: WorktreeDeleteConfirm,
        stakes: WorktreeStakes,
        root: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 数えている間にレールが変わっていたら（並べ替え・別の削除）、その index はもう別物。
        let same_target = self
            .project_sessions
            .projects
            .get(confirm.index)
            .is_some_and(|slot| slot.worktree.root() == root);
        if !same_target {
            return;
        }
        if stakes.is_recoverable() {
            let accent = self.accent();
            self.push_toast(
                SharedString::from(i18n::t!("worktree_delete.deleted_without_asking")),
                accent,
                cx,
            );
            self.delete_slot_worktree_impl(confirm.index, confirm.also_branch, window, cx);
            return;
        }
        confirm.stakes = Some(stakes);
        self.overlays.worktree_delete = Some(confirm);
        cx.notify();
    }

    pub(crate) fn dismiss_worktree_delete(&mut self, cx: &mut Context<Self>) {
        if self.overlays.worktree_delete.take().is_some() {
            cx.notify();
        }
    }

    /// ダイアログの「削除する」。ダイアログを出した後に削除が走る唯一の入口。
    /// 集計中（`stakes` が `None`）は押しても何もしない — 何を失うかを見せる前に消さない。
    pub(crate) fn confirm_worktree_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let counted = self
            .overlays
            .worktree_delete
            .as_ref()
            .is_some_and(|confirm| confirm.stakes.is_some());
        if !counted {
            return;
        }
        let Some(confirm) = self.overlays.worktree_delete.take() else {
            return;
        };
        if confirm.skip_next {
            let result = settings::set_user_value(
                cx,
                "confirm_worktree_delete",
                serde_json::Value::Bool(false),
            );
            self.report_settings_save(result, cx);
        }
        self.delete_slot_worktree_impl(confirm.index, confirm.also_branch, window, cx);
    }

    fn toggle_worktree_delete_skip(&mut self, cx: &mut Context<Self>) {
        if let Some(confirm) = self.overlays.worktree_delete.as_mut() {
            confirm.skip_next = !confirm.skip_next;
            cx.notify();
        }
    }

    /// 中央モーダル。**失うものを数えて見せる**のが主役で、ボタンは添え物。
    pub(crate) fn render_worktree_delete_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let confirm = self.overlays.worktree_delete.as_ref()?;
        let theme = self.theme.clone();
        let stakes = confirm.stakes;
        let recoverable = stakes.is_some_and(WorktreeStakes::is_recoverable);

        // 「失うもの」の行。数が 0 のものは出さない（0 件を並べても読ませるだけ）。
        let mut losses = div().flex().flex_col().gap(px(4.));
        match stakes {
            None => {
                losses = losses.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.fg2)
                        .child(SharedString::from(i18n::t!("worktree_delete.counting"))),
                );
            }
            Some(stakes) => {
                let loss_row =
                    |icon: &'static str, text: SharedString, danger: bool, theme: &Theme| {
                        div()
                            .flex()
                            .items_start()
                            .gap(px(7.))
                            .text_size(px(11.5))
                            .text_color(if danger { theme.err } else { theme.fg1 })
                            .child(div().flex_none().w(px(12.)).child(icon))
                            .child(div().flex_1().min_w_0().child(text))
                    };
                if stakes.dirty_files > 0 {
                    losses = losses.child(loss_row(
                        "⚠",
                        SharedString::from(i18n::t!(
                            "worktree_delete.dirty",
                            "n" => stakes.dirty_files
                        )),
                        true,
                        &theme,
                    ));
                }
                match stakes.unmerged_commits {
                    Some(count) if count > 0 => {
                        losses = losses.child(loss_row(
                            "⚠",
                            SharedString::from(i18n::t!(
                                "worktree_delete.unmerged",
                                "n" => count
                            )),
                            true,
                            &theme,
                        ));
                    }
                    None => {
                        losses = losses.child(loss_row(
                            "?",
                            SharedString::from(i18n::t!("worktree_delete.unknown_base")),
                            false,
                            &theme,
                        ));
                    }
                    _ => {}
                }
                if confirm.also_branch {
                    losses = losses.child(loss_row(
                        "⚠",
                        SharedString::from(i18n::t!(
                            "worktree_delete.branch_too",
                            "branch" => confirm.branch.clone().unwrap_or_default()
                        )),
                        true,
                        &theme,
                    ));
                }
                if recoverable && !confirm.also_branch {
                    losses = losses.child(loss_row(
                        "✓",
                        SharedString::from(i18n::t!("worktree_delete.safe")),
                        false,
                        &theme,
                    ));
                }
            }
        }

        let counting = stakes.is_none();
        let button = |id: &'static str, label: SharedString, danger: bool, theme: &Theme| {
            let (border, text) = if danger {
                (theme.err.alpha(0.7), theme.err)
            } else {
                (theme.border, theme.fg1)
            };
            div()
                .id(id)
                .px(px(14.))
                .py(px(5.))
                .rounded(px(6.))
                .border_1()
                .border_color(border)
                .text_size(px(12.))
                .text_color(text)
                .cursor_pointer()
                .hover(move |style| style.bg(theme.bg3))
                .child(label)
        };

        // 「次回から確認しない」は取り返しがつく削除にだけ効く ＝ ラベルでそう言い切る。
        let skip_row = div()
            .id("worktree-delete-skip")
            .flex()
            .items_center()
            .gap(px(7.))
            .cursor_pointer()
            .text_size(px(11.))
            .text_color(theme.fg2)
            .hover(|style| style.text_color(theme.fg1))
            .child(
                div()
                    .flex_none()
                    .size(px(13.))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(if confirm.skip_next {
                        self.accent()
                    } else {
                        theme.border
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(9.))
                    .text_color(self.accent())
                    .when(confirm.skip_next, |element| element.child("✓")),
            )
            // 文がダイアログの幅を超えるので折り返す（折り返さないと余白の外へはみ出す）。
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(SharedString::from(i18n::t!("worktree_delete.skip_next"))),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _window, cx| this.toggle_worktree_delete_skip(cx)),
            );

        let card = div()
            .w(px(420.))
            .flex()
            .flex_col()
            .gap(px(12.))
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
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg0)
                    .child(SharedString::from(if confirm.also_branch {
                        i18n::t!("worktree_delete.title_branch")
                    } else {
                        i18n::t!("worktree_delete.title")
                    })),
            )
            // 対象（名前 ⎇ ブランチ / パス）。**どれを消すのか**を取り違えないための行。
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(7.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(theme.fg0)
                                    .child(confirm.name.clone()),
                            )
                            .when_some(confirm.branch.clone(), |element, branch| {
                                element.child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(theme.fg2)
                                        .child(SharedString::from(format!("⎇ {branch}"))),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme.fg2)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(confirm.path.clone()),
                    ),
            )
            .child(div().h(px(1.)).bg(theme.border))
            .child(losses)
            .child(skip_row)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        button(
                            "worktree-delete-cancel",
                            SharedString::from(i18n::t!("worktree_delete.cancel")),
                            false,
                            &theme,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _window, cx| this.dismiss_worktree_delete(cx)),
                        ),
                    )
                    .child(
                        button(
                            "worktree-delete-go",
                            SharedString::from(i18n::t!("worktree_delete.confirm")),
                            true,
                            &theme,
                        )
                        // 集計中は押せない見た目にする（押しても `confirm_worktree_delete` が断る）。
                        .when(counting, |element| element.opacity(0.4).cursor_default())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.confirm_worktree_delete(window, cx)
                            }),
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
                // 背景クリックでキャンセル（破壊操作なので「外すと実行」には絶対にしない）。
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _window, cx| this.dismiss_worktree_delete(cx)),
                )
                .child(card)
                .into_any_element(),
        )
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// 試験の舞台: 実 git の本体 + 0/0 の worktree 1 本を開いた窓。
    /// `confirm` は設定 `confirm_worktree_delete`、`dirty` なら worktree に未コミットの変更を置く。
    struct Stage {
        base: PathBuf,
        worktree: PathBuf,
        index: usize,
    }

    impl Drop for Stage {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.base).ok();
        }
    }

    fn stage<'a>(
        name: &str,
        confirm: bool,
        dirty: bool,
        cx: &'a mut gpui::TestAppContext,
    ) -> Option<(Entity<Workspace>, &'a mut gpui::VisualTestContext, Stage)> {
        let base = std::env::temp_dir().join(format!(
            "necoder_worktree_delete_{name}_{}",
            std::process::id()
        ));
        std::fs::remove_dir_all(&base).ok();
        std::fs::create_dir_all(base.join("repo")).expect("作れる");
        let base = std::fs::canonicalize(&base).expect("解決できる");
        let repo = base.join("repo");
        let git = |args: &[&str]| {
            child_process::command("git")
                .current_dir(&repo)
                .args(["-c", "user.email=t@t", "-c", "user.name=t"])
                .args(args)
                .output()
                .expect("git を起動できる")
        };
        if !git(&["init", "-q", "-b", "main"]).status.success() {
            std::fs::remove_dir_all(&base).ok();
            return None;
        }
        std::fs::write(repo.join("a.txt"), "1\n").expect("書ける");
        git(&["add", "-A"]);
        git(&["commit", "-qm", "first"]);
        let worktree = base.join("repo-worktrees/task");
        git(&[
            "worktree",
            "add",
            "-q",
            "-b",
            "task/task",
            worktree.to_str().expect("utf8"),
        ]);
        assert!(worktree.exists());
        if dirty {
            std::fs::write(worktree.join("a.txt"), "2\n").expect("書ける");
        }

        let settings_path = base.join("settings.json");
        std::fs::write(
            &settings_path,
            format!(
                r#"{{"onboarded":true,"agent_prewarm":false,"confirm_worktree_delete":{confirm}}}"#
            ),
        )
        .expect("設定を書ける");
        cx.update(|cx| settings::init(Some(settings_path), None, cx));
        let folders = vec![repo.clone(), worktree.clone()];
        let (workspace, cx) =
            cx.add_window_view(|_, cx| Workspace::new(folders.clone(), Theme::dark(), None, cx));
        workspace.update_in(cx, |workspace, _window, _cx| {
            for session in &mut workspace.project_sessions.sessions {
                session._watch = None;
                session._watch_pump = None;
            }
        });
        let index = workspace.update_in(cx, |workspace, _window, _cx| {
            workspace
                .project_sessions
                .projects
                .iter()
                .position(|slot| slot.worktree.root() == worktree.as_path())
                .expect("worktree の slot がある")
        });
        Some((
            workspace,
            cx,
            Stage {
                base,
                worktree,
                index,
            },
        ))
    }

    fn toast_count(workspace: &Entity<Workspace>, cx: &mut gpui::VisualTestContext) -> usize {
        workspace.read_with(cx, |workspace, _cx| workspace.notifications.toasts.len())
    }

    /// 確認オン: 0/0 でもダイアログは出たまま。集計中の確定は断られ、キャンセルで何も消えず、
    /// 確定で消える。「次回から確認しない」を入れて確定すると設定がオフになる（設定画面で戻せる値）。
    #[gpui::test]
    fn with_confirmation_on_worktrees_are_deleted_only_after_confirming(
        cx: &mut gpui::TestAppContext,
    ) {
        let Some((workspace, cx, stage)) = stage("confirm_on", true, false, cx) else {
            return;
        };
        let index = stage.index;

        // 集計中に「削除する」を押しても消えない（何を失うかを見せる前）。
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.request_worktree_delete(index, false, window, cx);
            assert!(
                workspace.overlays.worktree_delete.is_some(),
                "確認オンなら先に出す"
            );
            workspace.confirm_worktree_delete(window, cx);
            assert!(
                workspace.overlays.worktree_delete.is_some(),
                "集計中は閉じない"
            );
        });
        assert!(stage.worktree.exists(), "集計中は消えない");
        cx.run_until_parked();
        workspace.update_in(cx, |workspace, _window, _cx| {
            let confirm = workspace
                .overlays
                .worktree_delete
                .as_ref()
                .expect("集計後もダイアログは出たまま");
            assert!(
                confirm.stakes.is_some_and(WorktreeStakes::is_recoverable),
                "0/0 と数えた"
            );
        });
        assert!(stage.worktree.exists(), "確定するまで消えない");

        // キャンセル → 何も消えない。
        workspace.update_in(cx, |workspace, _window, cx| {
            workspace.dismiss_worktree_delete(cx);
        });
        cx.run_until_parked();
        assert!(stage.worktree.exists(), "キャンセルでは消えない");
        workspace.update_in(cx, |workspace, _window, _cx| {
            assert!(workspace
                .project_sessions
                .projects
                .iter()
                .any(|slot| slot.worktree.root() == stage.worktree.as_path()));
        });

        // もう一度開き、「次回から確認しない」を入れて確定 → 消え、設定がオフになる。
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.request_worktree_delete(index, false, window, cx);
        });
        cx.run_until_parked();
        assert!(stage.worktree.exists());
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.toggle_worktree_delete_skip(cx);
            workspace.confirm_worktree_delete(window, cx);
        });
        cx.run_until_parked();
        assert!(!stage.worktree.exists(), "確定したら消える");
        let confirm_setting = cx.update(|_window, cx| settings::get(cx).confirm_worktree_delete);
        assert!(!confirm_setting, "ダイアログで切った値が設定に入る");
    }

    /// 確認オフで 0/0: ダイアログは出さず、数え終わるまでは消さない。数え終わったら消し、
    /// 確認なしで消したことをトーストで知らせる。
    #[gpui::test]
    fn with_confirmation_off_recoverable_worktrees_are_deleted_after_counting(
        cx: &mut gpui::TestAppContext,
    ) {
        let Some((workspace, cx, stage)) = stage("confirm_off", false, false, cx) else {
            return;
        };
        let index = stage.index;
        let toasts_before = toast_count(&workspace, cx);
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.request_worktree_delete(index, false, window, cx);
            assert!(
                workspace.overlays.worktree_delete.is_none(),
                "確認オフではダイアログを出さない（出してから閉じない）"
            );
        });
        assert!(stage.worktree.exists(), "数えている途中は消えない");
        assert_eq!(toast_count(&workspace, cx), toasts_before);
        cx.run_until_parked();
        assert!(!stage.worktree.exists(), "数え終わって 0/0 なら消える");
        let said_so = workspace.read_with(cx, |workspace, _cx| {
            workspace.notifications.toasts.iter().any(|toast| {
                toast.text.as_ref() == i18n::t!("worktree_delete.deleted_without_asking")
            })
        });
        assert!(said_so, "確認なしで消したとトーストで知らせる");
    }

    /// 確認オフでも、未コミットの変更があればダイアログを出し、確定するまで消さない。
    #[gpui::test]
    fn with_confirmation_off_worktrees_with_something_to_lose_still_ask(
        cx: &mut gpui::TestAppContext,
    ) {
        let Some((workspace, cx, stage)) = stage("confirm_off_dirty", false, true, cx) else {
            return;
        };
        let index = stage.index;
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.request_worktree_delete(index, false, window, cx);
        });
        cx.run_until_parked();
        workspace.update_in(cx, |workspace, _window, _cx| {
            let confirm = workspace
                .overlays
                .worktree_delete
                .as_ref()
                .expect("失うものがあれば確認オフでもダイアログを出す");
            let stakes = confirm.stakes.expect("数えた結果入りで出す");
            assert_eq!(stakes.dirty_files, 1);
            assert!(!stakes.is_recoverable());
        });
        assert!(stage.worktree.exists(), "確定するまで消えない");
        workspace.update_in(cx, |workspace, _window, cx| {
            workspace.dismiss_worktree_delete(cx);
        });
        cx.run_until_parked();
        assert!(stage.worktree.exists(), "キャンセルでは消えない");
    }

    /// 確認オフでも、統合先に入っていないコミットがあればダイアログを出す。
    #[gpui::test]
    fn with_confirmation_off_unmerged_commits_still_ask(cx: &mut gpui::TestAppContext) {
        let Some((workspace, cx, stage)) = stage("confirm_off_unmerged", false, false, cx) else {
            return;
        };
        let committed = child_process::command("git")
            .current_dir(&stage.worktree)
            .args(["-c", "user.email=t@t", "-c", "user.name=t"])
            .args(["commit", "-q", "--allow-empty", "-m", "task work"])
            .output()
            .expect("git を起動できる");
        assert!(committed.status.success());
        let index = stage.index;
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.request_worktree_delete(index, false, window, cx);
        });
        cx.run_until_parked();
        workspace.update_in(cx, |workspace, _window, _cx| {
            let confirm = workspace
                .overlays
                .worktree_delete
                .as_ref()
                .expect("未統合があれば確認オフでもダイアログを出す");
            let stakes = confirm.stakes.expect("数えた結果入りで出す");
            assert_eq!(stakes.unmerged_commits, Some(1));
        });
        assert!(stage.worktree.exists(), "確定するまで消えない");
    }
}
