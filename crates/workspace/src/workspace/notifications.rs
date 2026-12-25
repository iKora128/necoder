use super::system_notifications::AgentAlert;
use crate::workspace::*;

/// 右下のトースト 1 枚（UI-SPEC §8）。
pub(crate) struct Toast {
    /// 表示する文（1 行目 = 何ができなかったか・以降 = 理由）。他の module のテストが中身を確かめる。
    pub(crate) text: SharedString,
    color: Hsla,
    generation: u32,
    /// 押した時の行き先（無ければ押せない）。他の module のテストが確かめる。
    pub(crate) action: Option<ToastAction>,
}

/// トーストを押した時の行き先。
pub(crate) enum ToastAction {
    /// 権限待ちのスレッドへ飛ぶ（#2）。
    JumpToThread {
        session_index: usize,
        thread_index: usize,
    },
    /// トーストに収まらない全文（git フックの出力など）を読み取り専用タブで開く。
    OpenDetails { title: SharedString, text: String },
    /// 手元に置いたもの（ダウンロードしたファイル・O37）を Finder で見せる。
    Reveal { path: PathBuf },
    /// 押すとページを開く（更新の変更点・O45 / H17）。`label` はトーストの右の文字。
    OpenUrl { url: String, label: SharedString },
    /// 設定 › スマホ連携 の「登録済みの端末」を開く（新しい端末の登録の知らせ）。
    OpenRemoteDevices,
}

/// トーストが消えるまで。失敗の知らせは理由を読む時間が要るので長めにする。
const TOAST_LIFETIME: std::time::Duration = std::time::Duration::from_secs(5);
const FAILURE_TOAST_LIFETIME: std::time::Duration = std::time::Duration::from_secs(12);

/// 何を待って止まったか（承認 / 質問）。トーストの文と OS 通知の題が変わるだけで、扱いは同じ（O12）。
#[derive(Clone, Copy, PartialEq, Eq)]
enum WaitingFor {
    Permission,
    Question,
}

impl Workspace {
    pub(crate) fn on_panel_event(
        &mut self,
        panel: Entity<AgentPanel>,
        event: &agent_panel::PanelEvent,
        cx: &mut Context<Self>,
    ) {
        // 見た: Chat でも同じ（どのパネルでも通知は 1 か所に積まれている）。
        if let agent_panel::PanelEvent::ThreadViewed { thread_id, cleared } = event {
            self.mark_thread_notifications_read(&panel, thread_id, cx);
            if *cleared {
                cx.notify(); // レールの印と statusbar の集計を描き直す
            }
            return;
        }
        // Chat のパネルはプロジェクトの session ではない（TaskSpace も Captain も無い）。
        if self.chat_panel().as_ref() == Some(&panel) {
            self.on_chat_panel_event(&panel, event, cx);
            return;
        }
        let Some(session_index) = self
            .project_sessions
            .sessions
            .iter()
            .position(|session| session.fleet_agents.contains(&panel))
        else {
            return;
        };
        // 解決・取り消し・別の要求に替わった承認への Captain の推薦を捨てる（FLEET-V2 §5.5・次の承認待ちや
        // ターンの終わりはここを通る。推薦が無ければ何もしない）。
        self.prune_captain_recommendations(cx);
        // Chat の右で開いたスレッドから、エディタ領域を使う操作が来た: そのプロジェクトの Editor へ移る。
        // 開く物（pending_*）はいつもどおり session に積み、移った後の同じ effect cycle で消化される。
        if self.chat_mode()
            && self.chrome.chat_peek.as_ref() == Some(&panel)
            && self.peek_event_needs_editor(session_index, event)
        {
            self.chrome.pending_chat_peek_handoff = Some(panel.clone());
            cx.notify();
            // ⤢ は「Editor で開く」として扱う（Chat に AI 全画面は無い）。
            if matches!(event, agent_panel::PanelEvent::ToggleFullScreenRequest) {
                return;
            }
        }
        match event {
            agent_panel::PanelEvent::ThreadViewed { .. } => {} // 上で済ませた
            agent_panel::PanelEvent::HumanSend { thread, text } => {
                if is_captain_thread_name(thread.as_ref()) {
                    self.refresh_captain_context(session_index, &panel, thread, cx);
                }
                self.record_human_send(session_index, thread, text, cx);
            }
            agent_panel::PanelEvent::SeatViolation { thread, tool } => {
                // 席の決まりの漏れ（許可を求めずに編集された・FLEET-V2 §5.8-4）。ターンは止めてある。
                let text = SharedString::from(
                    i18n::t!("captain.seat_violation_news", "tool" => tool.as_ref()),
                );
                let accent = self.accent();
                // 押すと Captain へ（space 無しの Captain 行・O13 の `open_news_item`）。
                self.push_news(
                    NewsKind::Captain,
                    accent,
                    thread.clone(),
                    text.clone(),
                    None,
                );
                self.push_toast(
                    SharedString::from(format!("⚑ {thread} — {text}")),
                    accent,
                    cx,
                );
            }

            agent_panel::PanelEvent::TurnStarted { .. } => {
                self.transition_task_space(
                    session_index,
                    TaskPhase::Working,
                    "agent_turn_started",
                    None,
                    cx,
                );
            }
            agent_panel::PanelEvent::OpenHistoryRequest => {
                self.project_sessions.sessions[session_index].agent_panel = panel.clone();
                // window が無いので次の render で消化する（pending_transient_tab と同じ迂回・#5）。
                self.project_sessions.sessions[session_index].pending_open_history = true;
                cx.notify();
            }
            agent_panel::PanelEvent::ToggleFullScreenRequest => {
                if self.chrome.fleet_mode {
                    // Fleet では「全画面」= 舞台を 1 列にしてその Task だけを読む（⤢ と同じ）。
                    if (0..self.chrome.fleet_cells.len())
                        .any(|cell| self.fleet_cell_agent(cell).as_ref() == Some(&panel))
                    {
                        self.chrome.stage_columns = 1;
                        cx.notify();
                        return;
                    }
                }
                // child event の購読には Window が無い。ここで直接レイアウトだけ変えると、
                // 移設される AgentPanel の focus path が孤立して全 Workspace action が死ぬ。
                // Window を持つ effect-cycle の共通処理へ渡す（連続 2 回なら相殺）。
                self.chrome.pending_agent_full_screen_toggle =
                    !self.chrome.pending_agent_full_screen_toggle;
                cx.notify();
            }
            agent_panel::PanelEvent::TurnEnded {
                thread,
                thread_id,
                color,
                summary,
                digest,
                outcome,
                muted,
                unprompted,
            } => {
                self.project_sessions.sessions[session_index].waiting_thread = None;
                let completed = *outcome == agent_panel::TurnOutcome::Completed;
                let is_integration_slot = self
                    .project_sessions
                    .projects
                    .get(session_index)
                    .is_some_and(|slot| slot.task_space.is_integration());
                // Captain の采配は captain イベントとして監査（FLEET-V2 §5.6・ニュースは丸チップ）。
                if is_integration_slot && is_captain_thread_name(thread.as_ref()) {
                    if completed {
                        self.record_captain_decision(
                            session_index,
                            *color,
                            digest.as_ref(),
                            summary,
                            cx,
                        );
                    }
                    self.finish_captain_turn(session_index, completed, cx);
                }
                if let Some(slot) = self.project_sessions.projects.get_mut(session_index) {
                    if !slot.task_space.is_integration() {
                        // 確定値は digest（最後の発言の末尾・P1）。無ければ従来の経過 summary。
                        slot.task_space.result_summary =
                            Some(digest.clone().unwrap_or_else(|| summary.clone()));
                    }
                }
                let remaining = self.project_sessions.sessions[session_index]
                    .fleet_agents
                    .iter()
                    .flat_map(|panel| panel.read(cx).statuses())
                    .map(|status| status.activity)
                    .max_by_key(|activity| activity.urgency());
                let (phase, reason) = match remaining {
                    Some(agent_panel::ThreadActivity::Blocked) => {
                        (TaskPhase::Blocked, "another_agent_blocked")
                    }
                    Some(agent_panel::ThreadActivity::Working) => {
                        (TaskPhase::Working, "another_agent_working")
                    }
                    _ => (TaskPhase::ReviewReady, "all_agent_turns_ended"),
                };
                // 自分から動いた分には始まりの知らせ（作業中へ戻す）が無い。その間に人や Captain が先へ
                // 進めた Task（統合した・片付けた・直しを頼んだ…）を、確認待ちへ引き戻さない。
                let moved_on = *unprompted
                    && self
                        .project_sessions
                        .projects
                        .get(session_index)
                        .is_some_and(|slot| {
                            !matches!(
                                slot.task_space.phase,
                                TaskPhase::Working | TaskPhase::Blocked | TaskPhase::ReviewReady
                            )
                        });
                if !moved_on {
                    self.transition_task_space(session_index, phase, reason, digest.as_deref(), cx);
                }
                // Captain wake（§5.3・Task の Done 遷移で即時・自分自身=integration は起こさない）。
                if !is_integration_slot {
                    self.wake_captain(session_index, cx);
                }
                if !muted {
                    self.push_toast(
                        SharedString::from(format!("● {thread} — {summary}")),
                        *color,
                        cx,
                    );
                }
                // OS 通知（O12）。Captain の完了は自分で起きて采配した結果なので出さない
                // （Captain でも失敗・承認待ち・質問待ちは人の手番なので出す）。
                let captain_done = is_integration_slot
                    && is_captain_thread_name(thread.as_ref())
                    && *outcome == agent_panel::TurnOutcome::Completed;
                if !captain_done {
                    let place = self.notification_place(session_index);
                    let detail = digest.clone().unwrap_or_else(|| summary.clone());
                    self.post_agent_notification(
                        AgentAlert::from_outcome(*outcome),
                        &panel,
                        thread_id,
                        thread,
                        &place,
                        &detail,
                        *muted,
                        cx,
                    );
                }
                // Todo ボード: そのスレッドの実行中マーカーを解除し、板を読み直す
                // （エージェントが todos.md をチェックしたら watch より先に即反映・M12-10）。
                self.project_sessions.sessions[session_index]
                    .todo_panel
                    .update(cx, |panel, cx| panel.clear_running_color(*color, cx));
                self.reload_todo_board_for(session_index, cx);
            }
            agent_panel::PanelEvent::TurnFailed {
                thread,
                thread_id,
                color,
                message,
                muted,
            } => {
                self.project_sessions.sessions[session_index].waiting_thread = None;
                let another_running = self.project_sessions.sessions[session_index]
                    .fleet_agents
                    .iter()
                    .flat_map(|panel| panel.read(cx).statuses())
                    .any(|status| status.activity == agent_panel::ThreadActivity::Working);
                self.transition_task_space(
                    session_index,
                    if another_running {
                        TaskPhase::Working
                    } else {
                        TaskPhase::Failed
                    },
                    "agent_turn_failed",
                    Some(message),
                    cx,
                );
                // Captain wake（§5.3・Failed 遷移で即時）。Captain 自身の失敗は読んだ位置を進めない。
                let failed_slot = self.project_sessions.projects.get(session_index);
                if failed_slot.is_some_and(|slot| !slot.task_space.is_integration()) {
                    self.wake_captain(session_index, cx);
                } else if is_captain_thread_name(thread.as_ref()) {
                    self.finish_captain_turn(session_index, false, cx);
                }
                if !muted {
                    self.push_toast(
                        SharedString::from(format!("● {thread} — {message}")),
                        *color,
                        cx,
                    );
                }
                let place = self.notification_place(session_index);
                self.post_agent_notification(
                    AgentAlert::Failed,
                    &panel,
                    thread_id,
                    thread,
                    &place,
                    message,
                    *muted,
                    cx,
                );
            }
            agent_panel::PanelEvent::PermissionWaiting {
                thread,
                thread_id,
                thread_index,
                color,
                title,
                muted,
            } => self.on_thread_waiting(
                WaitingFor::Permission,
                session_index,
                &panel,
                thread,
                thread_id,
                *thread_index,
                *color,
                title,
                *muted,
                cx,
            ),
            // 質問（Elicitation）も承認待ちと同じ網に載せる（O12・以前は音だけだった）。
            agent_panel::PanelEvent::QuestionWaiting {
                thread,
                thread_id,
                thread_index,
                color,
                message,
                muted,
            } => self.on_thread_waiting(
                WaitingFor::Question,
                session_index,
                &panel,
                thread,
                thread_id,
                *thread_index,
                *color,
                message,
                *muted,
                cx,
            ),
            agent_panel::PanelEvent::ThreadAutoNamed { name } => {
                // 自動で名付けたブランチ（`task/task` など）を、この名前から改名する（O23・A23・予約した
                // Task だけ・1 回だけ）。
                self.rename_auto_branch(session_index, name.clone(), cx);
                // AI 命名の引き継ぎ（2026-07-24）: Task 名がプレースホルダ（"Task N"）のままなら
                // 最初のスレッド名を Task 名にする。手動改名済み（プレースホルダでない）は触らない。
                if let Some(slot) = self.project_sessions.projects.get_mut(session_index) {
                    if !slot.task_space.is_integration()
                        && is_placeholder_task_title(&slot.task_space.title)
                    {
                        slot.task_space.title = name.clone();
                        slot.name = name.clone();
                        self.persist_task_space(session_index, cx);
                        cx.notify();
                    }
                }
            }
            agent_panel::PanelEvent::SummaryReady { thread, tier2 } => {
                // Tier 2 要約（P4）を ledger にキャッシュ（再起動後も残る）。状態は運ばない＝上書きしない。
                let _ = thread;
                if let Some(slot) = self.project_sessions.projects.get(session_index) {
                    if !slot.task_space.is_integration() {
                        if let Some(storage) = self.persistence.storage.clone() {
                            let task_id = slot.task_space.id.as_str().to_string();
                            let payload =
                                serde_json::json!({ "tier2": tier2.as_ref() }).to_string();
                            cx.background_executor()
                                .spawn(async move {
                                    if let Err(error) =
                                        storage.append_task_event(&task_id, "tier2", &payload)
                                    {
                                        eprintln!("tier2 要約の記録に失敗: {error:#}");
                                    }
                                })
                                .detach();
                        }
                    }
                }
                // Captain バーの総括（編隊レベル）もこの遷移でデバウンス生成を蹴る。
                self.schedule_control_summary(cx);
                cx.notify();
            }
            agent_panel::PanelEvent::OpenDiffRequest {
                title,
                old_text,
                new_text,
            } => {
                // 提案 diff を transient タブでレビュー（M12-6）。window が要るのでイベントから取得不可 →
                // 承認カードはアクティブ窓でしか押せないため、直近 focus の window handle を使う。
                if let Some(diff_text) = project::unified_diff_texts(old_text, new_text, title) {
                    let mut buffer = Buffer::from_str(&diff_text);
                    buffer.set_read_only(true);
                    self.project_sessions.sessions[session_index].pending_transient_tab = Some((
                        PathBuf::from(i18n::t!("difftab.proposal_title", "title" => title)),
                        buffer,
                    ));
                    cx.notify();
                }
            }
            agent_panel::PanelEvent::OpenPathRequest { path, line, column } => {
                self.open_transcript_path(session_index, path.clone(), *line, *column, cx);
            }
            // ツールカードの `▣ プレビュー`: 最初からプレビュー表示で開く（source ⇄ は ⌘⇧V）。
            agent_panel::PanelEvent::OpenPreviewRequest { path } => {
                // 押した＝見たい。AI 全画面のままだと中央が Agent で、開いても出ない。
                self.exit_agent_full_screen(cx);
                self.project_sessions.sessions[session_index].pending_preview = Some(path.clone());
                cx.notify();
            }
            agent_panel::PanelEvent::ChatRowsChanged => {}
            agent_panel::PanelEvent::SettingsSaveFailed { message } => {
                self.push_failure_toast(message.clone(), None, cx);
            }
            // transcript の URL: localhost 系は Web タブ、それ以外は既定のブラウザ（`open_url`）。
            // SSH 先のプロジェクトのエージェントが出した localhost は SSH 先の物（R06）。
            agent_panel::PanelEvent::OpenUrlRequest { url } => {
                self.open_url_from_session(session_index, url, cx);
            }
            agent_panel::PanelEvent::FilesTouched { files, color } => {
                for file in files {
                    self.project_sessions.sessions[session_index]
                        .agent_touched
                        .insert(file.clone(), *color);
                    // 開いていれば gutter をスレッド色に（生中継の帰属・M12-3）。
                    if let Some(editor) = self.project_sessions.sessions[session_index]
                        .tabs
                        .iter()
                        .find(|tab| &tab.path == file)
                        .and_then(|tab| tab.editor().cloned())
                    {
                        let color = *color;
                        editor.update(cx, |view, cx| view.set_agent_mark_color(Some(color), cx));
                    }
                }
                cx.notify();
            }
        }
    }

    /// スレッドが人の手番（承認・質問）で止まった: statusbar の待ち表示・Task を Blocked へ・
    /// Captain を起こす予約・トースト（押すとそのスレッドへ）・OS 通知。`detail` = 何の許可か / 質問文。
    #[allow(clippy::too_many_arguments)]
    fn on_thread_waiting(
        &mut self,
        waiting_for: WaitingFor,
        session_index: usize,
        panel: &Entity<AgentPanel>,
        thread: &SharedString,
        thread_id: &SharedString,
        thread_index: usize,
        color: Hsla,
        detail: &SharedString,
        muted: bool,
        cx: &mut Context<Self>,
    ) {
        self.project_sessions.sessions[session_index].waiting_thread =
            Some((thread.clone(), color));
        cx.notify(); // 低頻度の承認待ち時計を root render から開始する（muted でも必要）。
        let reason = match waiting_for {
            WaitingFor::Permission => "permission_waiting",
            WaitingFor::Question => "question_waiting",
        };
        self.transition_task_space(
            session_index,
            TaskPhase::Blocked,
            reason,
            (!detail.is_empty()).then(|| detail.as_ref()),
            cx,
        );
        // Captain wake（§5.3・Blocked は 15s 閾値 = すぐ人間が答えたら起こさない）。
        let blocked_slot = self.project_sessions.projects.get(session_index);
        if blocked_slot.is_some_and(|slot| !slot.task_space.is_integration()) {
            self.wake_captain_for_blocked(session_index, cx);
        }
        if !muted {
            let waiting = match waiting_for {
                WaitingFor::Permission => i18n::t!("agent.waiting_permission"),
                WaitingFor::Question => i18n::t!("agent.waiting_question"),
            };
            self.push_toast_linked(
                SharedString::from(format!("● {thread} — {waiting}")),
                color,
                (self.project_sessions.sessions[session_index]
                    .fleet_agents
                    .len()
                    == 1)
                    .then_some((session_index, thread_index)),
                cx,
            );
        }
        let alert = match waiting_for {
            WaitingFor::Permission => AgentAlert::Permission,
            WaitingFor::Question => AgentAlert::Question,
        };
        let place = self.notification_place(session_index);
        self.post_agent_notification(alert, panel, thread_id, thread, &place, detail, muted, cx);
    }

    /// OS 通知の本文に出す「どこの」: Task ならその題、それ以外はプロジェクト名。
    fn notification_place(&self, session_index: usize) -> SharedString {
        self.project_sessions
            .projects
            .get(session_index)
            .map(|slot| {
                if slot.task_space.is_integration() {
                    slot.name.clone()
                } else {
                    slot.task_space.title.clone()
                }
            })
            .unwrap_or_default()
    }

    /// ニュースを積む（管制 P2・新しいものが先頭・上限 100）。
    /// **task_events へ書くのと同じ場所からだけ呼ぶ**（ニュース = 台帳の鏡。Captain の采配も同じ道）。
    pub(crate) fn push_news(
        &mut self,
        kind: NewsKind,
        color: Hsla,
        title: SharedString,
        text: SharedString,
        space: Option<SpaceId>,
    ) {
        let at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as i64)
            .unwrap_or(0);
        self.notifications.news.insert(
            0,
            NewsItem {
                at_ms,
                color,
                title,
                text,
                kind,
                space,
            },
        );
        self.notifications.news.truncate(100);
    }

    /// phase 遷移 1 件をニュース行の文へ写像する（mock の書式: 「承認待ち — 内容」「→ merge_ready — radar ✓」）。
    pub(crate) fn news_text_for_phase(
        phase: TaskPhase,
        digest: Option<&str>,
    ) -> (NewsKind, SharedString) {
        let text = match phase {
            TaskPhase::Blocked => i18n::t!("news.waiting", "title" => digest.unwrap_or("…")),
            TaskPhase::Failed => i18n::t!("news.failed", "detail" => digest.unwrap_or("")),
            _ => match digest {
                Some(digest) => format!("→ {} — {digest}", phase.as_str()),
                None => format!("→ {}", phase.as_str()),
            },
        };
        let kind = match phase {
            TaskPhase::Blocked => NewsKind::Permission,
            TaskPhase::Integrating | TaskPhase::Integrated => NewsKind::Integration,
            TaskPhase::ReviewReady => NewsKind::Digest,
            _ => NewsKind::PhaseChange,
        };
        (kind, SharedString::from(text))
    }

    /// Chat の右のスレッドから来たイベントのうち、Editor の画面が要る物。既定のアプリ・ブラウザへ
    /// 出すだけの物（フォルダ・necoder が描けない形式・localhost 以外の URL）は Chat に居たままでよい。
    fn peek_event_needs_editor(
        &self,
        session_index: usize,
        event: &agent_panel::PanelEvent,
    ) -> bool {
        match event {
            agent_panel::PanelEvent::OpenPathRequest { path, .. } => {
                let local = self
                    .project_sessions
                    .projects
                    .get(session_index)
                    .is_none_or(|slot| !slot.worktree.host().is_remote());
                !(local && (path.is_dir() || opens_in_default_app(path)))
            }
            agent_panel::PanelEvent::OpenPreviewRequest { .. }
            | agent_panel::PanelEvent::OpenDiffRequest { .. }
            | agent_panel::PanelEvent::OpenHistoryRequest
            | agent_panel::PanelEvent::ToggleFullScreenRequest => true,
            _ => false,
        }
    }

    /// トーストを積む（右下・5 秒で自動で消える・UI-SPEC §8）。
    /// transcript のパスリンクを開く（M12-17）。
    ///
    /// necoder が中で見せられるもの（テキスト/画像/PDF/HTML プレビュー）はタブで開き、
    /// フォルダと necoder が描けない形式だけ OS 既定へ回す。ROADMAP の当初案は「`.html` は
    /// ブラウザ」だったが、M14 で HTML プレビュータブが入り**エクスプローラのクリックは中で開く**
    /// ようになったため、同じファイルの開き方が経路で割れないよう中で開く側へ揃えた（2026-09-16）。
    pub(crate) fn open_transcript_path(
        &mut self,
        session_index: usize,
        path: PathBuf,
        line: Option<u32>,
        column: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let local = self
            .project_sessions
            .projects
            .get(session_index)
            .is_none_or(|slot| !slot.worktree.host().is_remote());
        // リモートのパスをこちら側で stat しても意味が無いので、判定はローカルの時だけ。
        if local && (path.is_dir() || opens_in_default_app(&path)) {
            if let Err(error) = project::open_with_default_app_local(&path) {
                eprintln!("既定アプリで開けない: {error:#}");
                let color = self
                    .project_sessions
                    .projects
                    .get(session_index)
                    .map(|slot| slot.color)
                    .unwrap_or_else(|| project_color(0));
                self.push_toast(
                    i18n::t!("link.open_failed", "target" => path.display().to_string()).into(),
                    color,
                    cx,
                );
            }
            return;
        }
        // ここから先はエディタ領域にタブを出す。AI 全画面のままだと中央が Agent に差し替わって
        // いて、開いても見えない（2026-11-12 報告）。クリック＝見たい意思なので畳む。
        self.exit_agent_full_screen(cx);
        // ローカルの `.html` を**行指定なしで**指された時は、ソースではなく整形プレビューを出す
        // （「見せたい」意図で貼られるため。行番号つきならその行の source を見たいので下へ流す）。
        // リモートの HTML は webview を持てない（`EditorView::html_preview` が local 限定）。
        if local && line.is_none() && lang::language_for_path(&path) == Some(lang::LanguageId::Html)
        {
            self.project_sessions.sessions[session_index].pending_preview = Some(path);
            cx.notify();
            return;
        }
        // 行/桁は 1 始まりで届く（`:0` は先頭扱い）。
        self.project_sessions.sessions[session_index].pending_navigation = Some((
            path,
            line.unwrap_or(1).saturating_sub(1) as usize,
            column.unwrap_or(1).saturating_sub(1) as usize,
        ));
        cx.notify();
    }

    pub(crate) fn push_toast(&mut self, text: SharedString, color: Hsla, cx: &mut Context<Self>) {
        self.push_toast_linked(text, color, None, cx);
    }

    /// ジャンプ先つきトースト。`link = Some((session_index, thread_index))` ならクリックで
    /// そのプロジェクト＋スレッドへ切り替える（権限待ち通知を押して当該タブへ飛ぶ・#2）。
    pub(crate) fn push_toast_linked(
        &mut self,
        text: SharedString,
        color: Hsla,
        link: Option<(usize, usize)>,
        cx: &mut Context<Self>,
    ) {
        let action = link.map(|(session_index, thread_index)| ToastAction::JumpToThread {
            session_index,
            thread_index,
        });
        self.push_toast_entry(text, color, action, TOAST_LIFETIME, cx);
    }

    /// 失敗の知らせ。`text` は要点（見出し + 理由の先頭）で、`details` が要点に収まらなければ
    /// 押すと全文を `title` のタブで開ける（フックの出力など・読む時間が要るので長めに出す）。
    pub(crate) fn push_failure_toast(
        &mut self,
        text: SharedString,
        details: Option<(SharedString, String)>,
        cx: &mut Context<Self>,
    ) {
        let color = self.accent();
        let action = details.map(|(title, text)| ToastAction::OpenDetails { title, text });
        self.push_toast_entry(text, color, action, FAILURE_TOAST_LIFETIME, cx);
    }

    /// 手元に置いたもの（`path`）の知らせ。押すと Finder で見せる。
    pub(crate) fn push_toast_revealing(
        &mut self,
        text: SharedString,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let color = self.accent();
        let action = Some(ToastAction::Reveal { path });
        self.push_toast_entry(text, color, action, TOAST_LIFETIME, cx);
    }

    /// 押すとページを開くトースト（読む時間が要るので長め）。
    pub(crate) fn push_toast_linking(
        &mut self,
        text: SharedString,
        url: String,
        label: SharedString,
        cx: &mut Context<Self>,
    ) {
        let color = self.accent();
        let action = Some(ToastAction::OpenUrl { url, label });
        self.push_toast_entry(text, color, action, FAILURE_TOAST_LIFETIME, cx);
    }

    /// スマホ連携に新しい端末が登録された知らせ。押すと登録済みの端末を開く（読む時間が要るので長め）。
    pub(crate) fn push_remote_device_toast(&mut self, text: SharedString, cx: &mut Context<Self>) {
        let color = self.accent();
        let action = Some(ToastAction::OpenRemoteDevices);
        self.push_toast_entry(text, color, action, FAILURE_TOAST_LIFETIME, cx);
    }

    /// 設定 › スマホ連携 を開く。
    pub(crate) fn open_remote_devices(&mut self, cx: &mut Context<Self>) {
        self.chrome.show_settings = true;
        self.exit_agent_full_screen(cx); // 全画面のままだと中央が Agent で設定が出ない
        self.refresh_settings_view(cx);
        self.chrome
            .settings_view
            .update(cx, |view, cx| view.open_remote_devices(cx));
        cx.notify();
    }

    fn push_toast_entry(
        &mut self,
        text: SharedString,
        color: Hsla,
        action: Option<ToastAction>,
        lifetime: std::time::Duration,
        cx: &mut Context<Self>,
    ) {
        self.notifications.toast_gen = self.notifications.toast_gen.wrapping_add(1);
        let generation = self.notifications.toast_gen;
        self.notifications.toasts.push(Toast {
            text,
            color,
            generation,
            action,
        });
        if self.notifications.toasts.len() > 4 {
            self.notifications.toasts.remove(0);
        }
        cx.notify();
        cx.spawn(async move |workspace, cx| {
            cx.background_executor().timer(lifetime).await;
            let _ = workspace.update(cx, |workspace, cx| {
                workspace
                    .notifications
                    .toasts
                    .retain(|toast| toast.generation != generation);
                cx.notify();
            });
        })
        .detach();
    }

    /// テスト用: 出ているトースト（本文, 全文つきか）。使うのは git のフックを走らせるテスト
    /// （`#[cfg(unix)]`）だけなので同じ条件で置く（Windows の `-D warnings` で未使用にならない）。
    #[cfg(all(test, unix))]
    pub(crate) fn toast_snapshot(&self) -> Vec<(String, bool)> {
        self.notifications
            .toasts
            .iter()
            .map(|toast| {
                (
                    toast.text.to_string(),
                    matches!(toast.action, Some(ToastAction::OpenDetails { .. })),
                )
            })
            .collect()
    }

    /// 開発用: 最後のトーストの「全文 ›」を押したのと同じ入口（`NECODER_GIT_PROBE` の `details`）。
    #[cfg(debug_assertions)]
    pub(crate) fn debug_open_last_toast_details(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let details =
            self.notifications
                .toasts
                .iter()
                .rev()
                .find_map(|toast| match &toast.action {
                    Some(ToastAction::OpenDetails { title, text }) => {
                        Some((title.clone(), text.clone()))
                    }
                    _ => None,
                });
        match details {
            Some((title, text)) => self.open_toast_details(title, text, window, cx),
            None => eprintln!("GIT_PROBE: 全文つきのトーストが無い"),
        }
    }

    /// トーストの「全文」を読み取り専用タブで開く（Editor で読む＝Fleet 中なら Editor へ出る）。
    fn open_toast_details(
        &mut self,
        title: SharedString,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.chrome.fleet_mode = false;
        let mut buffer = Buffer::from_str(&text);
        buffer.set_read_only(true);
        self.open_transient_tab(PathBuf::from(title.as_ref()), buffer, window, cx);
    }

    /// 通知（トースト等）から権限待ちスレッドへ飛ぶ。編隊/通常で herd 行クリックと同じ挙動にする。
    pub(crate) fn jump_to_thread(
        &mut self,
        session_index: usize,
        thread_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if session_index >= self.project_sessions.sessions.len() {
            return;
        }
        if self.chat_mode() {
            // Chat に居たまま右で開く（承認・質問にその場で答えられる）。
            let panel = self.project_sessions.sessions[session_index]
                .agent_panel
                .clone();
            self.open_chat_peek(panel, thread_index, window, cx);
        } else if self.chrome.fleet_mode {
            // 編隊モードは Agent ドックを出さない。当該エージェントをグリッドに出して拡大する。
            self.reveal_agent_in_fleet(session_index, thread_index, window, cx);
        } else {
            self.switch_project(session_index, window, cx);
            let panel = self.project_sessions.sessions[session_index]
                .agent_panel
                .clone();
            panel.update(cx, |panel, cx| panel.focus_thread(thread_index, cx));
            self.chrome.show_right = true;
            self.agent_active = true;
            cx.notify();
        }
    }

    /// トースト描画（右下スタック・M12-5）。
    pub(crate) fn render_toasts(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if self.notifications.toasts.is_empty() {
            return None;
        }
        let theme = self.theme.clone();
        Some(
            div()
                .absolute()
                .bottom(px(38.))
                .right(px(16.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .children(self.notifications.toasts.iter().map(|entry| {
                    // 長い本文（失敗の理由など）は左へはみ出さず折り返す。
                    let mut toast = div()
                        .id(("toast", entry.generation as usize))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .max_w(px(520.))
                        .px(px(12.))
                        .py(px(8.))
                        .bg(theme.bg2)
                        .border_1()
                        .border_color(entry.color.alpha(0.5))
                        .rounded(px(8.))
                        .shadow(vec![gpui::BoxShadow::new(
                            px(0.),
                            px(6.),
                            gpui::hsla(0., 0., 0., 0.4),
                        )
                        .blur_radius(px(16.))])
                        .text_size(px(12.))
                        .text_color(theme.fg0)
                        .child(div().min_w_0().child(entry.text.clone()));
                    match &entry.action {
                        // ジャンプ先つき（権限待ち）はクリックで当該タブへ飛べるようにする（#2）。
                        Some(ToastAction::JumpToThread {
                            session_index,
                            thread_index,
                        }) => {
                            let (session_index, thread_index) = (*session_index, *thread_index);
                            toast = toast.cursor_pointer().on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _event: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.jump_to_thread(session_index, thread_index, window, cx);
                                }),
                            );
                        }
                        // 全文つき（git フックの出力など）は押すと読み取り専用タブで開く。
                        Some(ToastAction::OpenDetails { title, text }) => {
                            let (title, text) = (title.clone(), text.clone());
                            toast = toast
                                .cursor_pointer()
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(px(11.))
                                        .text_color(theme.fg2)
                                        .child(SharedString::from(i18n::t!("toast.open_details"))),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(
                                        move |this, _event: &MouseDownEvent, window, cx| {
                                            cx.stop_propagation();
                                            this.open_toast_details(
                                                title.clone(),
                                                text.clone(),
                                                window,
                                                cx,
                                            );
                                        },
                                    ),
                                );
                        }
                        // 手元に置いたもの（ダウンロード）は押すと Finder で見せる。
                        Some(ToastAction::Reveal { path }) => {
                            let path = path.clone();
                            toast = toast
                                .cursor_pointer()
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(px(11.))
                                        .text_color(theme.fg2)
                                        .child(SharedString::from(i18n::t!(project::REVEAL_TOAST_KEY))),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(
                                        move |_this, _event: &MouseDownEvent, _window, cx| {
                                            cx.stop_propagation();
                                            cx.reveal_path(&path);
                                        },
                                    ),
                                );
                        }
                        // ページつき（更新の変更点）は押すと既定のブラウザで開く。
                        Some(ToastAction::OpenUrl { url, label }) => {
                            let url = url.clone();
                            toast = toast
                                .cursor_pointer()
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(px(11.))
                                        .text_color(theme.fg2)
                                        .child(label.clone()),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(
                                        move |_this, _event: &MouseDownEvent, _window, cx| {
                                            cx.stop_propagation();
                                            cx.open_url(&url);
                                        },
                                    ),
                                );
                        }
                        Some(ToastAction::OpenRemoteDevices) => {
                            toast = toast
                                .cursor_pointer()
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(px(11.))
                                        .text_color(theme.fg2)
                                        .child(SharedString::from(i18n::t!(
                                            "toast.remote_devices"
                                        ))),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(
                                        move |this, _event: &MouseDownEvent, _window, cx| {
                                            cx.stop_propagation();
                                            this.open_remote_devices(cx);
                                        },
                                    ),
                                );
                        }
                        None => {}
                    }
                    toast
                }))
                .into_any_element(),
        )
    }

    // ── hot exit（クラッシュ耐性・M10。置き場 = Turso storage crate） ──

    // dirty バッファのスナップショットを（2 秒デバウンスで）DB へ書く。クリーンになった分は消す。
    // 編集の notify 毎に呼ばれるが、世代番号で最後の 1 回だけ実行される。書き込みは背景。
}

/// necoder が中で描けない形式（= クリックしたら OS 既定へ回す）。
/// テキスト・画像・PDF・HTML は中のタブで開けるのでここには入れない。
fn opens_in_default_app(path: &Path) -> bool {
    let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else {
        return false;
    };
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "zip"
            | "gz"
            | "tgz"
            | "bz2"
            | "xz"
            | "7z"
            | "rar"
            | "dmg"
            | "pkg"
            | "app"
            | "mp4"
            | "mov"
            | "m4v"
            | "avi"
            | "mkv"
            | "mp3"
            | "wav"
            | "aiff"
            | "m4a"
            | "flac"
            | "xlsx"
            | "xls"
            | "docx"
            | "doc"
            | "pptx"
            | "ppt"
            | "sketch"
            | "psd"
            | "ai"
            | "key"
            | "numbers"
            | "pages"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// エージェントが自分から動いた分の終わりは、人が先へ進めた Task を確認待ちへ引き戻さない（統合した
    /// Task がまた「要対応」に並ぶ）。まだ見ていない Task なら、新しい結果をニュースに載せる。
    #[gpui::test]
    fn unprompted_work_does_not_reopen_a_task_that_moved_on(cx: &mut gpui::TestAppContext) {
        let base = std::env::temp_dir().join(format!("necoder_unprompted_{}", std::process::id()));
        std::fs::remove_dir_all(&base).ok();
        let folders = vec![base.join("main"), base.join("task")];
        for folder in &folders {
            std::fs::create_dir_all(folder).expect("作れる");
        }
        let settings_path = base.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"onboarded":true,"agent_prewarm":false}"#,
        )
        .expect("設定を書ける");
        cx.update(|cx| settings::init(Some(settings_path), None, cx));
        let (workspace, cx) =
            cx.add_window_view(|_, cx| Workspace::new(folders, Theme::dark(), None, cx));
        let panel = workspace.update(cx, |workspace, _| {
            for session in &mut workspace.project_sessions.sessions {
                session._watch = None;
                session._watch_pump = None;
            }
            workspace.project_sessions.projects[1].task_space.kind = SpaceKind::Task;
            workspace.project_sessions.sessions[1].agent_panel.clone()
        });
        // その段階の Task で 1 回分が終わった後の、段階とニュースの行数。
        let after = |phase: TaskPhase, unprompted: bool, cx: &mut gpui::VisualTestContext| {
            workspace.update(cx, |workspace, _| {
                workspace.project_sessions.projects[1].task_space.phase = phase;
                workspace.notifications.news.clear();
            });
            panel.update(cx, |_, cx| {
                cx.emit(agent_panel::PanelEvent::TurnEnded {
                    thread: "スレッド1".into(),
                    thread_id: "t1".into(),
                    color: gpui::hsla(0., 0., 0.5, 1.),
                    summary: "完了".into(),
                    digest: Some("CI が通りました".into()),
                    outcome: agent_panel::TurnOutcome::Completed,
                    muted: true,
                    unprompted,
                })
            });
            cx.run_until_parked();
            workspace.read_with(cx, |workspace, _| {
                (
                    workspace.project_sessions.projects[1].task_space.phase,
                    workspace.notifications.news.len(),
                )
            })
        };
        for phase in [
            TaskPhase::ChangesRequested,
            TaskPhase::MergeReady,
            TaskPhase::Integrating,
            TaskPhase::Integrated,
            TaskPhase::Failed,
            TaskPhase::Archived,
        ] {
            assert_eq!(after(phase, true, cx), (phase, 0));
        }
        for phase in [
            TaskPhase::Working,
            TaskPhase::Blocked,
            TaskPhase::ReviewReady,
        ] {
            assert_eq!(after(phase, true, cx), (TaskPhase::ReviewReady, 1));
        }
        assert_eq!(
            after(TaskPhase::Integrated, false, cx),
            (TaskPhase::ReviewReady, 1),
            "送った文への返事は、これまでどおり確認待ちにする"
        );
        std::fs::remove_dir_all(&base).ok();
    }

    /// `.html` は「ブラウザ」でも「ソース」でもなく **necoder の整形プレビュー**で開く
    /// （2026-09-16・ユーザー判断）。ただし行番号つきで指された時はその行の source を見たい。
    #[test]
    fn html_links_choose_preview_only_without_a_line_number() {
        let html = Path::new("docs/index.html");
        assert_eq!(
            lang::language_for_path(html),
            Some(lang::LanguageId::Html),
            "HTML の判定は lang に一本化している"
        );
        assert!(!opens_in_default_app(html), "OS 既定へ回さない");
    }

    #[test]
    fn default_app_is_only_for_what_necoder_cannot_draw() {
        // necoder が中で見せられるもの = タブで開く（HTML は M14 のプレビュー、画像・PDF は専用タブ）。
        for inside in [
            "docs/index.html",
            "crates/ui/src/links.rs",
            "assets/logo.png",
            "docs/spec.pdf",
            "README",
            ".gitignore",
        ] {
            assert!(
                !opens_in_default_app(Path::new(inside)),
                "necoder の中で開きたい: {inside}"
            );
        }
        // 中で描けないものだけ OS 既定へ。
        for outside in ["dist/necoder.dmg", "note.xlsx", "clip.MP4", "song.wav"] {
            assert!(
                opens_in_default_app(Path::new(outside)),
                "OS 既定へ回したい: {outside}"
            );
        }
    }
}
