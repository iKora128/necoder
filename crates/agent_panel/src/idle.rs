//! idle — **使っていないスレッドのエージェントを止める**（idle メモリ予算の回収弁）。
//!
//! エージェントは 1 本で 350〜700 MB を握る（実測 2026-09-19: `npm exec` のラッパー 48 MB +
//! アダプタの node 65 MB + claude 本体 230〜570 MB）。しかも一度起こすとスレッドを閉じるまで
//! 生き続けるので、開きっぱなしのスレッドが 20 本ある窓では necoder 本体 291 MB に対して
//! エージェントが 7.8 GB を握っていた。
//!
//! 止めても会話は失われない — 次の送信で `session/load` が同じ会話を引き継ぐ（復帰の代償は
//! 初回応答が数秒遅れることだけ）。だから止めてよいのは**会話を引き継げるスレッドだけ**:
//! エージェントが `loadSession` を広告していて、セッション id を控えてある場合。
//!
//! 返事が終わっていても、**裏の作業を待っている間は止めない**。Claude は裏で走らせたコマンドの終わりや
//! 自分で予約した時刻に、送信を待たずに動き直す。プロセスごと止めると、その見張りも消える（2026-12-23・
//! 公開作業を任せた Claude が CI を裏で待っている間に止まり、CI が通った後の続きをする者がいなかった）。
//! 何が残っているかは `AgentEvent::BackgroundWork`（`acp_client::background`）で届く。終わらない物を
//! 抱えたまま残り続けないよう、待つのは最後に動いてから [`BACKGROUND_WAIT_LIMIT_MS`] まで。残った物が
//! あるまま止める時は、スレッドに一言残す。
//!
//! 常時回る時計は持たない。セッションが立った時・ターンが終わった時・裏の作業が変わった時に一発の
//! タイマーを仕掛け、止めてよくなる時刻に見に来る（何も起きていない間は CPU を使わない）。

use super::*;

/// 裏の作業を待つ上限（ミリ秒・最後に動いてから数える）。
///
/// 終わる仕事はこの中に収まる: Claude Code が裏のコマンドを走らせておくのは長くて 2 時間、自分で決める
/// 次の起床は 1 時間先まで（どちらも Claude Code の決まり）。過ぎても残っているのは終わらない見張りや
/// 何時間も先の予約で、待ち続けると使っていない 1 本が何百 MB も握る元の問題に戻る。
const BACKGROUND_WAIT_LIMIT_MS: i64 = 2 * 60 * 60_000;

/// 予約した時刻を過ぎてから、動き出すのを待つ分（ミリ秒）。
const WAKEUP_SLACK_MS: i64 = 2 * 60_000;

impl AgentPanel {
    /// このパネルの猶予（ミリ秒）。`None` = 止めない（設定が 0 分）。Chat は何本も開いたままになりがち
    /// なので別の設定を持つ。
    fn idle_grace_ms(&self, cx: &App) -> Option<i64> {
        let settings = settings::get(cx);
        let minutes = if self.chat_mode {
            settings.chat.idle_stop_minutes
        } else {
            settings.agent_idle_stop_minutes
        };
        (minutes > 0).then_some(minutes as i64 * 60_000)
    }

    /// 次の見回りを予約する（セッションが立った時・ターンが終わった時・裏の作業が変わった時）。
    ///
    /// いちばん早く止めてよくなるスレッドに合わせる。今は止められないスレッドも猶予が明ける頃には
    /// 止められるかもしれないので、遅くともその時には見に来る。
    pub(crate) fn schedule_idle_agent_sweep(&mut self, cx: &mut Context<Self>) {
        let Some(grace_ms) = self.idle_grace_ms(cx) else {
            return;
        };
        let after_grace = now_unix_ms() + grace_ms;
        let at_ms = self
            .next_idle_stop_at(grace_ms)
            .map_or(after_grace, |at_ms| at_ms.min(after_grace));
        self.sweep_idle_agents_at(at_ms, cx);
    }

    /// `at_ms`（unix ms）を過ぎた頃に見回る。予約は 1 つだけで、仕掛け直すと前の予約は消える。
    fn sweep_idle_agents_at(&mut self, at_ms: i64, cx: &mut Context<Self>) {
        let wait_ms = (at_ms - now_unix_ms()).max(0) as u64;
        let delay = std::time::Duration::from_millis(wait_ms + 5_000);
        self.idle_sweep = Some(cx.spawn(async move |panel, cx| {
            cx.background_executor().timer(delay).await;
            panel
                .update(cx, |panel, cx| {
                    panel.idle_sweep = None;
                    panel.stop_idle_agents(cx);
                    // まだ早かったスレッドがあれば、その時刻にまた来る（無ければ時計を止める）。
                    let next = panel
                        .idle_grace_ms(cx)
                        .and_then(|grace_ms| panel.next_idle_stop_at(grace_ms));
                    if let Some(at_ms) = next {
                        panel.sweep_idle_agents_at(at_ms, cx);
                    }
                })
                .ok();
        }));
    }

    /// 止められるスレッドのうち、いちばん早く止めてよくなる時刻。
    fn next_idle_stop_at(&self, grace_ms: i64) -> Option<i64> {
        self.threads
            .iter()
            .filter(|thread| Self::can_stop_agent_of(thread))
            .map(|thread| Self::idle_stop_at(thread, grace_ms))
            .min()
    }

    /// 猶予を過ぎて静かなスレッドのエージェントを止める。止めた本数を返す。
    ///
    /// 止めないもの: 走行中・承認待ち・回答待ち・送信待ちの入力があるスレッド、会話を引き継げない
    /// スレッド（止めると文脈が失われる）、まだ猶予の内のスレッド、裏の作業を待っているスレッド。
    pub fn stop_idle_agents(&mut self, cx: &mut Context<Self>) -> usize {
        let Some(grace_ms) = self.idle_grace_ms(cx) else {
            return 0;
        };
        let now = now_unix_ms();
        self.stop_agents_where(|thread| Self::idle_stop_at(thread, grace_ms) < now, cx)
    }

    /// 静かで会話を引き継げるスレッドのエージェントを、猶予を待たずに今止める（リソースの画面の
    /// 「使っていないエージェントを止める」・O22）。止める条件は猶予以外 [`Self::stop_idle_agents`] と同じ
    /// ＝裏の作業を待っているエージェントは「使っていない」に入らない。
    pub fn stop_quiet_agents(&mut self, cx: &mut Context<Self>) -> usize {
        let now = now_unix_ms();
        self.stop_agents_where(|thread| !Self::waits_for_background(thread, now), cx)
    }

    /// いま止められるエージェントの数（[`Self::stop_quiet_agents`] が止める数）。
    pub fn stoppable_agent_count(&self) -> usize {
        let now = now_unix_ms();
        self.threads
            .iter()
            .filter(|thread| {
                Self::can_stop_agent_of(thread) && !Self::waits_for_background(thread, now)
            })
            .count()
    }

    /// 止めてよいスレッドか: エージェントが動いていて、走行中・承認待ち・回答待ちでなく、送信待ちの
    /// 入力も応答待ちの差し込みも無く、会話を引き継げる。
    fn can_stop_agent_of(thread: &Thread) -> bool {
        let quiet = matches!(
            thread.activity(),
            ThreadActivity::Idle | ThreadActivity::Done { .. }
        ) && thread.queued_prompts.is_empty()
            && thread.steering.is_none();
        let resumable = thread.session_resumable && thread.acp_session_id.is_some();
        thread.command_tx.is_some() && quiet && resumable
    }

    /// 自動で止めてよくなる時刻（unix ms）。猶予が明けていても、裏の作業を待っている間は先へ延ばす。
    fn idle_stop_at(thread: &Thread, grace_ms: i64) -> i64 {
        let quiet_until = thread.last_active_at_ms + grace_ms;
        Self::background_wait_until(thread, |_| true)
            .map_or(quiet_until, |until| until.max(quiet_until))
    }

    fn waits_for_background(thread: &Thread, now_ms: i64) -> bool {
        Self::background_wait_until(thread, |_| true).is_some_and(|until| until >= now_ms)
    }

    /// 裏のコマンドの結果か、1 回きりの予約を待っているか。繰り返す予約だけなら false（残っている限り
    /// 終わらない。スリープの抑止が数えると、コンピュータが二度と寝なくなる）。
    pub(crate) fn waits_for_one_time_work(thread: &Thread, now_ms: i64) -> bool {
        Self::background_wait_until(thread, |wakeup| !wakeup.repeats)
            .is_some_and(|until| until >= now_ms)
    }

    /// 裏の作業をいつまで待つか（unix ms）。待つものが無ければ `None`。予約は `counts` が選んだ物だけを
    /// 数える。
    fn background_wait_until(
        thread: &Thread,
        counts: impl Fn(&acp_client::background::Wakeup) -> bool,
    ) -> Option<i64> {
        let limit = thread.last_active_at_ms + BACKGROUND_WAIT_LIMIT_MS;
        let work = &thread.background;
        if work.running || work.tasks > 0 {
            return Some(limit);
        }
        work.wakeups
            .iter()
            // 上限より先の予約（毎朝の確認など）は待たない。
            .filter(|wakeup| wakeup.at_ms <= limit && counts(wakeup))
            .map(|wakeup| {
                if wakeup.repeats {
                    // 2 回目からの時刻は届かない。起きている間は「最後に動いた時刻」が進むので続く。
                    limit
                } else {
                    wakeup.at_ms + WAKEUP_SLACK_MS
                }
            })
            .max()
    }

    /// Chat: 止めておいたエージェントを、入力欄に打ち始めた時点で起こし直す。
    ///
    /// 起こし直した Claude は、claude.ai のコネクタ（Gmail など）の一覧を起動の後で取りに行く。
    /// 送信で起こすと一覧が揃うまで最初の指示を待たせる（acp_client の `connector_grace`）ので、
    /// 打っている間に起こしておけば、その待ちが表に出ない。会話を引き継げるスレッドだけ
    /// （`session/load` で同じ会話に戻る）。1 回止めるごとに 1 回だけ試す（起こせなくても連打しない）。
    pub(crate) fn wake_agent_for_typing(&mut self, cx: &mut Context<Self>) {
        if !self.chat_mode {
            return;
        }
        let index = self.active;
        let Some(thread) = self.threads.get(index) else {
            return;
        };
        if thread.command_tx.is_some()
            || thread.running
            || !thread.session_resumable
            || thread.acp_session_id.is_none()
            || self.typing_woken.contains(&thread.id)
        {
            return;
        }
        if self.composer.read(cx).plain_text().trim().is_empty() {
            return;
        }
        self.typing_woken.insert(thread.id.clone());
        let Some(cwd) = self.session_cwd(index) else {
            return;
        };
        // 起こせなければ黙る（送れば同じ経路で理由が出る）。
        let Ok((command_tx, serial, usage_key)) = self.start_session(index, cwd, cx) else {
            return;
        };
        if let Some(thread) = self.threads.get_mut(index) {
            thread.command_tx = Some(command_tx);
            thread.session_serial = serial;
            thread.usage_key = Some(usage_key);
            thread.session_lost = false;
            thread.session_seated = thread.seat.is_some();
        }
        cx.notify();
    }

    /// 止めてよいスレッドのうち、`stop` が選んだもののエージェントを止める。
    fn stop_agents_where(
        &mut self,
        stop: impl Fn(&Thread) -> bool,
        cx: &mut Context<Self>,
    ) -> usize {
        let now = now_unix_ms();
        let mut stopped = Vec::new();
        let mut unsaved = Vec::new();
        for (index, thread) in self.threads.iter_mut().enumerate() {
            if !Self::can_stop_agent_of(thread) || !stop(thread) {
                continue;
            }
            thread.command_tx = None;
            // 自分で止めたセッションの終了を「切れました」と報告させない（先張りの畳みと同じ作法）。
            thread.session_serial = 0;
            stopped.push(index);
            // 裏の作業と予約はプロセスごと消える。黙って消すと、続きが来ない訳が誰にも分からない。
            if std::mem::take(&mut thread.background).is_pending(now) {
                thread
                    .entries
                    .push(Entry::Notice(SharedString::from(i18n::t!(
                        "agent.idle_stop_divider"
                    ))));
            }
            // 止めたら本文はもう届かない。まだ DB に無い分（上の区切りと、動いているかを知らせてこない
            // エージェントがターンの後に書いた分）を書く。
            if thread.has_unsaved_entries() {
                unsaved.push(index);
            }
            // 次に打ち始めたら、また起こし直してよい。
            self.typing_woken.remove(&thread.id);
        }
        if stopped.is_empty() {
            return 0;
        }
        for index in unsaved {
            self.persist_thread(index);
        }
        for index in &stopped {
            self.tidy_chat_dir(*index);
        }
        self.sync_running_registry(cx);
        self.refresh_chat_rows(cx);
        cx.notify();
        stopped.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use acp_client::background::{BackgroundWork, Wakeup};

    fn settings_for_test(cx: &mut gpui::TestAppContext, label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "necoder_agent_idle_{label}_{}_{}.json",
            std::process::id(),
            now_unix_ms()
        ));
        std::fs::write(
            &path,
            r#"{"onboarded":true,"agent_prewarm":false,"agent_idle_stop_minutes":15}"#,
        )
        .unwrap();
        cx.update(|cx| settings::init(Some(path.clone()), None, cx));
        path
    }

    /// 送信路だけ持つ（実エージェントを起こさない）、会話を引き継げるスレッドにする。
    fn live_thread(name: &str, last_active_at_ms: i64) -> Thread {
        let (command_tx, _commands) = mpsc::unbounded::<SessionCommand>();
        let mut thread = Thread::empty(name.to_string(), 0);
        thread.command_tx = Some(command_tx);
        thread.acp_session_id = Some(format!("session-{name}"));
        thread.session_resumable = true;
        thread.last_active_at_ms = last_active_at_ms;
        thread
    }

    #[gpui::test]
    fn only_quiet_resumable_threads_past_the_grace_are_stopped(cx: &mut gpui::TestAppContext) {
        let settings_path = settings_for_test(cx, "rules");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let long_ago = now_unix_ms() - 60 * 60_000;
            let mut running = live_thread("running", long_ago);
            running.running = true;
            let mut queued = live_thread("queued", long_ago);
            queued.queued_prompts.push("次にこれ".into());
            let mut cannot_resume = live_thread("no-load-session", long_ago);
            cannot_resume.session_resumable = false;
            let recent = live_thread("recent", now_unix_ms());
            let mut finished = live_thread("finished-unseen", long_ago);
            finished.done = Some(TurnEnd::Completed);
            panel.threads = vec![
                live_thread("quiet", long_ago),
                running,
                queued,
                cannot_resume,
                recent,
                finished,
            ];
            panel.active = 0;

            assert_eq!(panel.stop_idle_agents(cx), 2);
            let alive: Vec<&str> = panel
                .threads
                .iter()
                .filter(|thread| thread.command_tx.is_some())
                .map(|thread| thread.name.as_ref())
                .collect();
            assert_eq!(
                alive,
                vec!["running", "queued", "no-load-session", "recent"],
                "止まるのは、静かで・引き継げて・猶予を過ぎたスレッドだけ"
            );
            let quiet = &panel.threads[0];
            assert!(
                !quiet.session_lost,
                "自分で止めたものを「切れました」にしない"
            );
            assert_eq!(
                quiet.acp_session_id.as_deref(),
                Some("session-quiet"),
                "次の送信で同じ会話を引き継ぐための id は残す"
            );
        });
        let _ = std::fs::remove_file(settings_path);
    }

    /// リソースの画面から「今止める」: 猶予は待たないが、止めてよい条件は同じ（O22）。
    #[gpui::test]
    fn quiet_agents_can_be_stopped_now_without_waiting(cx: &mut gpui::TestAppContext) {
        let settings_path = settings_for_test(cx, "now");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let mut running = live_thread("running", now_unix_ms());
            running.running = true;
            let mut cannot_resume = live_thread("no-load-session", now_unix_ms());
            cannot_resume.session_resumable = false;
            panel.threads = vec![
                live_thread("just-used", now_unix_ms()),
                running,
                cannot_resume,
            ];
            panel.active = 0;
            assert_eq!(panel.stoppable_agent_count(), 1);
            assert_eq!(
                panel.stop_quiet_agents(cx),
                1,
                "使った直後でも静かなら止める"
            );
            assert_eq!(panel.stoppable_agent_count(), 0);
            assert!(panel.threads[1].command_tx.is_some(), "走行中は止めない");
            assert!(
                panel.threads[2].command_tx.is_some(),
                "引き継げない会話は止めない"
            );
        });
        std::fs::remove_file(settings_path).ok();
    }

    /// `/compact` は**いつでも**押せる: 弁が止めた後も（次の送信が `session/load` で引き継ぐ）、実行中も
    /// （キューに積んでターン完了後に送る・二重には積まない）、トークン数を報告しないエージェントでも。
    /// 押せないのは、送る先の会話が無い（id も送信路も無い＝一度も起こしていない）スレッドだけ。
    #[gpui::test]
    fn compact_is_always_available_once_a_conversation_exists(cx: &mut gpui::TestAppContext) {
        let settings_path = settings_for_test(cx, "compact");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let long_ago = now_unix_ms() - 60 * 60_000;
            let quiet = live_thread("quiet", long_ago);
            let mut running = live_thread("running", long_ago);
            running.running = true;
            let mut no_usage = live_thread("no-usage", long_ago);
            no_usage.tokens_used = 0;
            let never_started = Thread::empty("never-started".to_string(), 0);
            panel.threads = vec![quiet, running, no_usage, never_started];
            panel.active = 0;

            assert!(panel.threads[0].can_compact());
            assert_eq!(panel.stop_idle_agents(cx), 2);
            assert!(panel.threads[0].command_tx.is_none(), "弁が止めた");
            assert!(
                panel.threads[0].can_compact(),
                "止めても id が残る＝次の送信が引き継ぐので /compact は出したまま"
            );
            assert!(
                panel.threads[2].can_compact(),
                "使用量を報告しないエージェントでも出す"
            );
            assert!(
                !panel.threads[3].can_compact(),
                "送信路も id も無い（一度も起こしていない）スレッドには出さない"
            );

            // 実行中に押すとキューへ（composer の送信と同じ）。2 度押しても 1 つ。
            panel.active = 1;
            assert!(panel.threads[1].can_compact(), "実行中でも押せる");
            panel.compact_context(cx);
            panel.compact_context(cx);
            assert_eq!(
                panel.threads[1].queued_prompts,
                vec!["/compact".to_string()],
                "実行中の /compact はターン完了後に送るキューへ・二重には積まない"
            );
        });
        std::fs::remove_file(settings_path).ok();
    }

    /// 先張りのまま 1 度も送らないセッションにはターン終了が来ない。立った時の予約で回収する
    /// （2026-11-04・これが無くて 13 本が 1 時間以上残っていた）。
    #[gpui::test]
    fn a_session_that_never_ran_a_turn_is_still_swept(cx: &mut gpui::TestAppContext) {
        let settings_path = settings_for_test(cx, "never-used");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            panel.threads = vec![live_thread("prewarmed", 0)];
            panel.active = 0;
            panel.on_event(
                0,
                AgentEvent::SessionStarted {
                    session_id: "session-prewarmed".into(),
                    resumed: false,
                    resumable: true,
                    steerable: false,
                },
                cx,
            );
            // 時計は仮想なので、壁時計で見る「最後に使った時刻」だけ猶予の外へ置く。
            panel.threads[0].last_active_at_ms = 0;
        });
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(15 * 60 + 6));
        cx.run_until_parked();
        panel.update(cx, |panel, _cx| {
            assert!(
                panel.threads[0].command_tx.is_none(),
                "ターンが無くても猶予が明けたら止まる"
            );
        });
        std::fs::remove_file(settings_path).ok();
    }

    /// エージェントが自分から動き直した分も「使った」に数える。裏の作業の知らせや予約した起床で始まる
    /// 走りにはターンが無く、`TurnEnded` は来ない（2026-12-23・CI を裏で待っていた Claude が、待つ間に
    /// 何度も働いていたのに、最後の返答から 15 分で止まった）。
    #[gpui::test]
    fn work_the_agent_starts_on_its_own_counts_as_use(cx: &mut gpui::TestAppContext) {
        let settings_path = settings_for_test(cx, "own-work");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let long_ago = now_unix_ms() - 60 * 60_000;
            panel.threads = vec![
                live_thread("woke-up", long_ago),
                live_thread("only-metadata", long_ago),
            ];
            panel.active = 0;
            panel.on_event(0, AgentEvent::AgentChunk("CI が通りました。".into()), cx);
            // 返事の後に遅れて届くだけの更新は、働いたうちに入らない（数えると止まらなくなる）。
            panel.on_event(1, AgentEvent::TitleChanged(Some("公開作業".into())), cx);
            panel.on_event(
                1,
                AgentEvent::Usage {
                    used: 1200,
                    size: 200_000,
                },
                cx,
            );

            assert_eq!(panel.stop_idle_agents(cx), 1);
            assert!(
                panel.threads[0].command_tx.is_some(),
                "自分から動き直した直後は止めない"
            );
            assert!(panel.threads[1].command_tx.is_none());
        });
        std::fs::remove_file(settings_path).ok();
    }

    /// ターンの外で働いた後も、見回りがもう一度来る（来ないと、今度は止まらずに残り続ける）。
    #[gpui::test]
    fn the_sweep_comes_back_after_work_outside_a_turn(cx: &mut gpui::TestAppContext) {
        let settings_path = settings_for_test(cx, "sweep-again");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let minutes = |minutes: u64| std::time::Duration::from_secs(minutes * 60 + 6);
        panel.update(cx, |panel, cx| {
            panel.threads = vec![live_thread("woke-up", 0)];
            panel.active = 0;
            panel.on_event(
                0,
                AgentEvent::SessionStarted {
                    session_id: "session-woke-up".into(),
                    resumed: false,
                    resumable: true,
                    steerable: false,
                },
                cx,
            );
        });
        cx.executor().advance_clock(minutes(10));
        panel.update(cx, |panel, cx| {
            panel.on_event(0, AgentEvent::AgentChunk("CI が通りました。".into()), cx);
        });
        // セッションが立った時の見回りはここで来る。働いたばかりなので止めない。
        cx.executor().advance_clock(minutes(5));
        cx.run_until_parked();
        panel.update(cx, |panel, _cx| {
            assert!(panel.threads[0].command_tx.is_some());
            // 時計は仮想なので、実時間で見る「最後に使った時刻」だけ猶予の外へ置く。
            panel.threads[0].last_active_at_ms = 0;
        });
        cx.executor().advance_clock(minutes(15));
        cx.run_until_parked();
        panel.update(cx, |panel, _cx| {
            assert!(
                panel.threads[0].command_tx.is_none(),
                "静かになって猶予が明けたら止まる"
            );
        });
        std::fs::remove_file(settings_path).ok();
    }

    fn background(tasks: usize, wakeups: Vec<Wakeup>) -> BackgroundWork {
        BackgroundWork {
            running: false,
            tasks,
            wakeups,
        }
    }

    fn wakeup(at_ms: i64, repeats: bool) -> Wakeup {
        Wakeup {
            id: None,
            at_ms,
            repeats,
        }
    }

    fn alive(panel: &AgentPanel) -> Vec<&str> {
        panel
            .threads
            .iter()
            .filter(|thread| thread.command_tx.is_some())
            .map(|thread| thread.name.as_ref())
            .collect()
    }

    /// 一言（`Entry::Notice`）が残ったスレッド。
    fn told(panel: &AgentPanel) -> Vec<&str> {
        panel
            .threads
            .iter()
            .filter(|thread| matches!(thread.entries.last(), Some(Entry::Notice(_))))
            .map(|thread| thread.name.as_ref())
            .collect()
    }

    /// 裏の作業を待っている間は止めない。待つのは上限までで、残った物があるまま止める時だけ一言残す
    /// （2026-12-23: 裏の `gh pr checks --watch` と 25 分後の起床を待つ Claude が 15 分で止まった）。
    #[gpui::test]
    fn agents_waiting_for_background_work_are_kept_until_the_limit(cx: &mut gpui::TestAppContext) {
        let settings_path = settings_for_test(cx, "waiting");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let now = now_unix_ms();
            let minutes = |count: i64| count * 60_000;
            let thread = |name: &str, quiet_minutes: i64, work: BackgroundWork| {
                let mut thread = live_thread(name, now - minutes(quiet_minutes));
                thread.background = work;
                thread
            };
            let mut running = thread("running-on-its-own", 40, background(0, Vec::new()));
            running.background.running = true;
            panel.threads = vec![
                thread("command", 40, background(1, Vec::new())),
                running,
                thread(
                    "wake-up",
                    20,
                    background(0, vec![wakeup(now + minutes(5), false)]),
                ),
                thread(
                    "loop",
                    40,
                    background(0, vec![wakeup(now - minutes(10), true)]),
                ),
                // ここから下は止まる。
                thread("nothing-left", 40, background(0, Vec::new())),
                thread(
                    "woke-up-already",
                    40,
                    background(0, vec![wakeup(now - minutes(10), false)]),
                ),
                thread("endless-command", 121, background(1, Vec::new())),
                thread(
                    "every-morning",
                    20,
                    background(0, vec![wakeup(now + minutes(900), true)]),
                ),
            ];
            panel.active = 0;

            assert_eq!(panel.stop_idle_agents(cx), 4);
            assert_eq!(
                alive(panel),
                vec!["command", "running-on-its-own", "wake-up", "loop"]
            );
            assert_eq!(told(panel), vec!["endless-command", "every-morning"]);
            assert_eq!(
                panel.threads[6].background,
                BackgroundWork::default(),
                "止めたプロセスの仕事は残っていない"
            );
        });
        std::fs::remove_file(settings_path).ok();
    }

    /// 止める時に、まだ DB に無い本文と区切りを書く。動いているかを知らせてこないエージェントが
    /// ターンの後に書いた分は、ここが最後の機会になる。一度も送っていないスレッドは、知らせの行が
    /// 載っていても書かない（送っていない会話が履歴に出る）。
    #[gpui::test]
    fn stopping_saves_what_is_not_in_the_database_yet(cx: &mut gpui::TestAppContext) {
        let settings_path = settings_for_test(cx, "save-on-stop");
        // フォルダごと消す（DB が横に作る `-wal` なども残さない）。
        let folder = settings_path.with_extension("");
        let storage = storage::Storage::open(&folder.join("necoder.db")).expect("DB を開ける");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            panel.set_storage(storage.clone(), cx);
            let long_ago = now_unix_ms() - 60 * 60_000;
            let mut wrote_later = live_thread("wrote-later", 0);
            wrote_later.entries = vec![Entry::Agent("返事".into())];
            let mut far_wakeup = live_thread("far-wakeup", long_ago);
            far_wakeup.entries = vec![Entry::Agent("明日の朝に確認します".into())];
            far_wakeup.background =
                background(0, vec![wakeup(now_unix_ms() + 9 * 60 * 60_000, true)]);
            let mut never_sent = live_thread("never-sent", long_ago);
            never_sent.entries = vec![Entry::Agent("MCP サーバを渡せませんでした".into())];
            let ids = [&wrote_later, &far_wakeup, &never_sent].map(|thread| thread.id.clone());
            panel.threads = vec![wrote_later, far_wakeup, never_sent];
            panel.active = 0;
            panel.persist_thread(0);
            panel.persist_thread(1);
            panel.on_event(0, AgentEvent::AgentChunk("遅れて届いた続き".into()), cx);
            panel.threads[0].last_active_at_ms = long_ago;

            assert_eq!(panel.stop_idle_agents(cx), 3);
            let saved = |id: &str| -> Vec<(String, String)> {
                storage.load_recent_turns(id, 10).expect("turns を読める")
            };
            let row = |role: &str, content: &str| (role.to_string(), content.to_string());
            assert_eq!(
                saved(&ids[0]),
                vec![row("agent", "返事"), row("agent", "遅れて届いた続き")]
            );
            assert_eq!(
                saved(&ids[1]),
                vec![
                    row("agent", "明日の朝に確認します"),
                    row("notice", &i18n::t!("agent.idle_stop_divider")),
                ]
            );
            assert!(saved(&ids[2]).is_empty());
            let listed = storage.load_threads().expect("threads を読める");
            assert!(
                !listed.iter().any(|(id, ..)| *id == ids[2]),
                "送っていないスレッドは履歴に出さない"
            );
        });
        std::fs::remove_file(settings_path).ok();
        std::fs::remove_dir_all(folder).ok();
    }

    /// 「今止める」（リソースの画面・休ませる）も、裏の作業を待っているエージェントは残す。
    #[gpui::test]
    fn stopping_now_leaves_agents_that_wait(cx: &mut gpui::TestAppContext) {
        let settings_path = settings_for_test(cx, "manual-waiting");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let mut waiting = live_thread("waiting", now_unix_ms());
            waiting.background = background(1, Vec::new());
            panel.threads = vec![waiting, live_thread("quiet", now_unix_ms())];
            panel.active = 0;

            assert_eq!(panel.stoppable_agent_count(), 1);
            assert_eq!(panel.stop_quiet_agents(cx), 1);
            assert_eq!(alive(panel), vec!["waiting"]);
        });
        std::fs::remove_file(settings_path).ok();
    }

    /// 待っているスレッドにも見回りは来る: 裏の作業が片付けば猶予の後に、片付かなければ上限の後に止まる。
    #[gpui::test]
    fn the_sweep_follows_the_background_work(cx: &mut gpui::TestAppContext) {
        let settings_path = settings_for_test(cx, "follow-background");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        let minutes = |minutes: u64| std::time::Duration::from_secs(minutes * 60 + 6);
        let command_running = AgentEvent::BackgroundWork(background(1, Vec::new()));
        panel.update(cx, |panel, cx| {
            panel.threads = vec![live_thread("finishes", 0), live_thread("never-ends", 0)];
            panel.active = 0;
            panel.on_event(0, command_running.clone(), cx);
            panel.on_event(1, command_running, cx);
        });
        cx.executor().advance_clock(minutes(15));
        cx.run_until_parked();
        panel.update(cx, |panel, cx| {
            assert_eq!(alive(panel), vec!["finishes", "never-ends"]);
            panel.on_event(0, AgentEvent::BackgroundWork(BackgroundWork::default()), cx);
            // 時計は仮想なので、実時間で見る「最後に使った時刻」だけ猶予の外（上限の内）へ置く。
            for thread in &mut panel.threads {
                thread.last_active_at_ms = now_unix_ms() - 16 * 60_000;
            }
        });
        cx.executor().advance_clock(minutes(15));
        cx.run_until_parked();
        panel.update(cx, |panel, _cx| {
            assert_eq!(alive(panel), vec!["never-ends"], "片付いた方だけが止まる");
            assert_eq!(told(panel), Vec::<&str>::new());
            panel.threads[1].last_active_at_ms = 0;
        });
        cx.executor().advance_clock(minutes(120));
        cx.run_until_parked();
        panel.update(cx, |panel, _cx| {
            assert_eq!(alive(panel), Vec::<&str>::new(), "上限を過ぎたら止まる");
            assert_eq!(told(panel), vec!["never-ends"]);
        });
        std::fs::remove_file(settings_path).ok();
    }

    /// 新しいプロセスは、前のプロセスが抱えていた仕事を引き継がない。
    #[gpui::test]
    fn a_new_session_starts_with_no_background_work(cx: &mut gpui::TestAppContext) {
        let settings_path = settings_for_test(cx, "new-process");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            let mut thread = live_thread("restarted", 0);
            thread.background = background(2, vec![wakeup(i64::MAX, true)]);
            panel.threads = vec![thread];
            panel.active = 0;
            panel.on_event(
                0,
                AgentEvent::SessionStarted {
                    session_id: "session-restarted".into(),
                    resumed: true,
                    resumable: true,
                    steerable: false,
                },
                cx,
            );
            assert_eq!(panel.threads[0].background, BackgroundWork::default());
        });
        std::fs::remove_file(settings_path).ok();
    }

    /// 先張りだけで畳まれた白紙のスレッドは、次のセッションで「引き継げなかった」と言わない。
    #[gpui::test]
    fn a_blank_thread_is_not_told_it_lost_a_conversation(cx: &mut gpui::TestAppContext) {
        let settings_path = settings_for_test(cx, "blank-note");
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            panel.threads = vec![live_thread("blank", 0)];
            panel.active = 0;
            panel.on_event(
                0,
                AgentEvent::SessionStarted {
                    session_id: "session-new".into(),
                    resumed: false,
                    resumable: true,
                    steerable: false,
                },
                cx,
            );
            assert!(panel.threads[0].session_note.is_none());
        });
        std::fs::remove_file(settings_path).ok();
    }

    #[gpui::test]
    fn zero_minutes_turns_the_valve_off(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "necoder_agent_idle_off_{}_{}.json",
            std::process::id(),
            now_unix_ms()
        ));
        std::fs::write(&path, r#"{"onboarded":true,"agent_idle_stop_minutes":0}"#).unwrap();
        cx.update(|cx| settings::init(Some(path.clone()), None, cx));
        let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
        panel.update(cx, |panel, cx| {
            panel.threads = vec![live_thread("quiet", 0)];
            panel.active = 0;
            assert_eq!(panel.stop_idle_agents(cx), 0);
            assert!(panel.threads[0].command_tx.is_some());
        });
        let _ = std::fs::remove_file(path);
    }
}
