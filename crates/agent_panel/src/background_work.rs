//! background_work — **ターンの外で続いている仕事**を、終了の確認・スリープの抑止・完了の知らせに数える。
//!
//! Claude は返事を終えた後も、裏のコマンドの結果や予約した時刻を待ち、送信を待たずに自分から動き直す。
//! 画面では「待機中」のままなので、放っておくと ⌘Q で確認なしに止まり、コンピュータごと寝てしまい、
//! 続きを書き終えても誰も気づかない。何が残っているかは `AgentEvent::BackgroundWork`
//! （`acp_client::background`）で届く。
//!
//! **終了の確認**（[`UnfinishedWork`]・`quit_guard.rs`）: 止めると失われる仕事を、1 スレッドに 1 つ返す。
//! `Thread::activity` は画面に出す状態なので変えない（タブ・レール・Dock バッジなども読んでいる）。
//!
//! **スリープの抑止**（[`AwakeNeed`]・`keep_awake.rs`）: 終了の確認は人が目の前にいる時に聞くので、残って
//! いる物を全部数える。こちらは誰も見ていない間も効き続けるので、放っておいても終わる物だけを数える:
//! 人の答えを待つだけのスレッド、繰り返す予約、自動停止と同じ上限（`idle.rs`）を過ぎた待ちは入れない。
//!
//! **完了の知らせ**（[`OwnRuns`]）: 自分から動いた分に `TurnEnded` は来ない。代わりに、`running` がターンの
//! 外で立ってから下りるまでを 1 回の走りとして追う（下りた時には本文が出そろっている）。走るたびには
//! 知らせない。CI を何分かおきに見に行く Claude は、そのたびに走って「まだです」と書くので、毎回鳴らすと
//! 本当に終わった時が埋もれる。知らせるのは次の時だけで、ほかの走りは本文を保存するだけにする:
//!
//! - **待っていた物が減ったか、無くなった**＝何かが終わって、その続きを書き終えた。見張りを仕掛け直した
//!   だけなら、1 つ終わって 1 つ増えるので数は変わらない
//! - **途中で承認か質問で人を呼んだ**。待ちの印（ステータスバー・Task の「止まっている」）を下ろすのも、
//!   この知らせだけ

use super::*;
use acp_client::background::BackgroundWork;

/// エージェントのプロセスを止めると失われる仕事（1 スレッドに 1 つ）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnfinishedWork {
    /// 走っている（送った文への返事と、返事の後に自分から動いている分）。
    Running,
    /// 承認・質問への答えを待っている。
    WaitingForPerson,
    /// 裏の作業の結果か、予約した時刻を待っている。
    WaitingForBackground,
}

/// コンピュータを寝かせないでほしい訳（後ろほど強い）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AwakeNeed {
    /// 裏のコマンドの結果か、1 回きりの予約の時刻を待っている。
    Waiting,
    /// 走っている。寝ると、その場で途切れる。
    Running,
}

impl Thread {
    fn unfinished_work(&self, now_ms: i64) -> Option<UnfinishedWork> {
        match self.activity() {
            ThreadActivity::Working => Some(UnfinishedWork::Running),
            ThreadActivity::Blocked => Some(UnfinishedWork::WaitingForPerson),
            ThreadActivity::Idle | ThreadActivity::Done { .. } => {
                // 終わったプロセスの控えは、次に起こすまで残っている。もう止まっているので数えない。
                self.command_tx.as_ref()?;
                if self.background.running {
                    Some(UnfinishedWork::Running)
                } else {
                    self.background
                        .is_pending(now_ms)
                        .then_some(UnfinishedWork::WaitingForBackground)
                }
            }
        }
    }

    fn awake_need(&self, now_ms: i64) -> Option<AwakeNeed> {
        match self.unfinished_work(now_ms) {
            Some(UnfinishedWork::Running) => Some(AwakeNeed::Running),
            // 人が戻って答えるまで進まない。
            Some(UnfinishedWork::WaitingForPerson) => None,
            // 予約した時刻が来てから動き出すまでの少しの間は、残っている物が無いように見える。
            Some(UnfinishedWork::WaitingForBackground) | None => (self.command_tx.is_some()
                && AgentPanel::waits_for_one_time_work(self, now_ms))
            .then_some(AwakeNeed::Waiting),
        }
    }
}

/// 自分から動いた走りの控え（スレッドに 1 つ）。
#[derive(Default)]
pub(crate) struct OwnRuns {
    /// 最後に静かになった時（返事か、自分から動いた走りの終わり）に待っていた物の数。裏の作業が終わった
    /// 知らせは走り出す前に届くので、走り出してから数えると、もう減った後になる。
    waiting_when_quiet: usize,
    current: Option<OwnRun>,
}

struct OwnRun {
    started_at: std::time::Instant,
    /// 本文を書いたか、道具を使った（起きただけの走りは知らせない）。
    worked: bool,
    /// 承認か質問で人を呼んだ。
    asked: bool,
}

impl OwnRuns {
    /// ターンの外で届いた 1 件を見る。知らせる走りが終わった時に、その長さを返す。
    pub(crate) fn observe(
        &mut self,
        event: &AgentEvent,
        now_ms: i64,
    ) -> Option<std::time::Duration> {
        match event {
            AgentEvent::BackgroundWork(work) if work.running => {
                self.current.get_or_insert_with(|| OwnRun {
                    started_at: std::time::Instant::now(),
                    worked: false,
                    asked: false,
                });
                None
            }
            AgentEvent::BackgroundWork(work) => {
                let run = self.current.take()?;
                let waiting = work.waiting_count(now_ms);
                let before = std::mem::replace(&mut self.waiting_when_quiet, waiting);
                let finished_something = waiting == 0 || waiting < before;
                (run.asked || (run.worked && finished_something)).then(|| run.started_at.elapsed())
            }
            AgentEvent::AgentChunk(_) | AgentEvent::ToolStarted(_) => {
                if let Some(run) = &mut self.current {
                    run.worked = true;
                }
                None
            }
            _ => None,
        }
    }

    /// 承認か質問で人を呼んだ（自動で許可した要求では呼ばない）。
    pub(crate) fn asked_a_person(&mut self) {
        if let Some(run) = &mut self.current {
            run.asked = true;
        }
    }

    /// 送った文への返事が終わった。ここから先を、自分から動いた分として数え直す（途中だった走りの終わりは、
    /// 返事の終わりがもう知らせている）。
    pub(crate) fn turn_ended(&mut self, work: &BackgroundWork, now_ms: i64) {
        *self = Self {
            waiting_when_quiet: work.waiting_count(now_ms),
            current: None,
        };
    }
}

impl AgentPanel {
    /// このパネルのエージェントを止めると失われる仕事（終了の確認・窓を閉じる時）。
    pub fn unfinished_work(&self) -> Vec<UnfinishedWork> {
        let now = now_unix_ms();
        self.threads
            .iter()
            .filter_map(|thread| thread.unfinished_work(now))
            .collect()
    }

    /// コンピュータを寝かせないでほしい訳のうち、いちばん強い物（スリープの抑止）。無ければ `None`。
    ///
    /// 時間が過ぎるだけでも変わる（待つ上限）。変わったことは知らせないので、聞く側が時々聞き直す。
    pub fn awake_need(&self) -> Option<AwakeNeed> {
        let now = now_unix_ms();
        self.threads
            .iter()
            .filter_map(|thread| thread.awake_need(now))
            .max()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use acp_client::background::{BackgroundWork, Wakeup};

    /// 設定と DB を置くフォルダ。設定では、名前や要約を AI に付けさせない（本物のエージェントを起こさない）。
    fn folder_for_test(cx: &mut gpui::TestAppContext, label: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "necoder_agent_own_run_{label}_{}_{}",
            std::process::id(),
            now_unix_ms()
        ));
        std::fs::create_dir_all(&folder).expect("テスト用のフォルダを作れる");
        let settings_path = folder.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"onboarded":true,"agent_prewarm":false,"agent_auto_name":false,"tier2_summaries":false}"#,
        )
        .expect("テスト用の設定を書ける");
        cx.update(|cx| settings::init(Some(settings_path), None, cx));
        folder
    }

    /// エージェントからの知らせ: 走っているか・裏で動いている物の数。
    fn work(running: bool, tasks: usize) -> AgentEvent {
        AgentEvent::BackgroundWork(BackgroundWork {
            running,
            tasks,
            wakeups: Vec::new(),
        })
    }

    /// 同じく、裏で動いている物は無く、起床を 1 つ予約している。起きた後の予約は、時刻を過ぎたまま残る。
    fn wakeup(running: bool, minutes_from_now: i64) -> AgentEvent {
        AgentEvent::BackgroundWork(BackgroundWork {
            running,
            tasks: 0,
            wakeups: vec![Wakeup {
                id: None,
                at_ms: now_unix_ms() + minutes_from_now * 60_000,
                repeats: false,
            }],
        })
    }

    fn wrote(text: &str) -> AgentEvent {
        AgentEvent::AgentChunk(text.into())
    }

    fn turn_ended() -> AgentEvent {
        AgentEvent::TurnEnded {
            reason: TurnEnd::Completed,
        }
    }

    /// 見ていない画面のパネル 1 枚と、そこから出た完了の知らせ（終わり方と最後の発言）。
    struct Watched {
        panel: Entity<AgentPanel>,
        notices: Rc<RefCell<Vec<(TurnOutcome, String)>>>,
        folder: PathBuf,
    }

    impl Watched {
        fn new<'a>(
            label: &str,
            cx: &'a mut gpui::TestAppContext,
        ) -> (Self, &'a mut gpui::VisualTestContext) {
            let folder = folder_for_test(cx, label);
            // 保存した返事と、その後に書いた分は別の発言になる（実際と同じ）。DB が無いとつながる。
            let storage = storage::Storage::open(&folder.join("necoder.db")).expect("DB を開ける");
            let (panel, cx) = cx.add_window_view(|_window, cx| AgentPanel::new(Theme::dark(), cx));
            panel.update(cx, |panel, cx| panel.set_storage(storage, cx));
            let notices = Rc::new(RefCell::new(Vec::new()));
            let recorder = notices.clone();
            cx.update(|_window, cx| {
                cx.subscribe(&panel, move |_panel, event: &PanelEvent, _cx| {
                    if let PanelEvent::TurnEnded {
                        outcome, digest, ..
                    } = event
                    {
                        let last_words = digest.clone().unwrap_or_default().to_string();
                        recorder.borrow_mut().push((*outcome, last_words));
                    }
                })
                .detach();
            });
            (
                Self {
                    panel,
                    notices,
                    folder,
                },
                cx,
            )
        }

        /// フォルダごと消す（DB が横に作る `-wal` なども残さない）。
        fn discard(self) {
            if let Err(error) = std::fs::remove_dir_all(&self.folder) {
                eprintln!("テスト用のフォルダを消せない: {error}");
            }
        }

        /// 知らせを順に届け、その間に出た完了の知らせを返す。完了の音は、その知らせと同じ数だけ鳴る。
        fn play(
            &self,
            events: impl IntoIterator<Item = AgentEvent>,
            cx: &mut gpui::VisualTestContext,
        ) -> Vec<(TurnOutcome, String)> {
            self.panel.update(cx, |panel, cx| {
                panel.window_active = false;
                for event in events {
                    panel.on_event(0, event, cx);
                }
            });
            cx.run_until_parked();
            let notices = self.notices.take();
            let sounds = sound::PLAYED.take();
            let chimes = sounds
                .iter()
                .filter(|cue| matches!(cue, sound::Cue::Done))
                .count();
            assert_eq!(chimes, notices.len(), "{notices:?}");
            notices
        }

        /// 送った文への返事（裏の作業を `tasks` 本残して終わる）。知らせが 1 つ出て、それを見る。
        fn reply_leaving(&self, tasks: usize, cx: &mut gpui::VisualTestContext) {
            let notices = self.play(
                [
                    AgentEvent::TurnStarted,
                    work(true, tasks),
                    wrote("裏で待っています"),
                    work(false, tasks),
                    turn_ended(),
                ],
                cx,
            );
            assert_eq!(notices, [completed("裏で待っています")]);
            self.look(cx);
        }

        /// 見た（未確認の印を消す）。
        fn look(&self, cx: &mut gpui::VisualTestContext) {
            self.panel.update(cx, |panel, _| {
                panel.threads[0].done = None;
                panel.threads[0].done_at = None;
            });
        }

        fn activity(&self, cx: &mut gpui::VisualTestContext) -> ThreadActivity {
            self.panel
                .read_with(cx, |panel, _| panel.threads[0].activity())
        }
    }

    fn completed(last_words: &str) -> (TurnOutcome, String) {
        (TurnOutcome::Completed, last_words.to_string())
    }

    /// 裏で待っていた物が終わって、その続きを書き終えたら、ふつうの返事の終わりと同じに知らせる。
    /// ターンの終わりは来ないので、以前は音も通知も未確認の印も無く、開いて見るまで気づけなかった。
    #[gpui::test]
    fn finishing_what_it_waited_for_is_announced_like_a_reply(cx: &mut gpui::TestAppContext) {
        let (watched, cx) = Watched::new("finished", cx);
        watched.reply_leaving(1, cx);

        // 裏のコマンドが終わる → 自分から動く → 書く。書いている途中では知らせない。
        let notices = watched.play(
            [work(false, 0), work(true, 0), wrote("CI が通りました")],
            cx,
        );
        assert_eq!(notices, [], "書いている途中では知らせない");
        assert_eq!(watched.activity(cx), ThreadActivity::Idle);

        let notices = watched.play([work(false, 0)], cx);
        assert_eq!(notices, [completed("CI が通りました")]);
        assert_eq!(
            watched.activity(cx),
            ThreadActivity::Done { interrupted: false },
            "見ていない間に終わったので、未確認の印が付く"
        );
        watched.panel.read_with(cx, |panel, _| {
            assert!(panel.statuses()[0].just_finished, "終わった瞬間に光らせる");
        });
        watched.discard();
    }

    /// 待っている物の数が変わらない走り（CI を何分かおきに見に行く・見張りを仕掛け直す）では知らせない。
    /// 見に行くたびに音と通知が出ると、いつ本当に終わったのかが分からなくなる。
    #[gpui::test]
    fn checking_on_work_that_is_still_running_stays_quiet(cx: &mut gpui::TestAppContext) {
        let (watched, cx) = Watched::new("polling", cx);
        watched.play(
            [
                AgentEvent::TurnStarted,
                wakeup(true, 5),
                wrote("5 分後に見ます"),
                wakeup(false, 5),
                turn_ended(),
            ],
            cx,
        );
        watched.look(cx);

        for _ in 0..3 {
            // 予約した時刻に起きて、見て、次を予約する。
            let notices = watched.play(
                [
                    wakeup(true, -1),
                    wrote("まだ走っています"),
                    wakeup(true, 5),
                    wakeup(false, 5),
                ],
                cx,
            );
            assert_eq!(notices, []);
        }
        // 予約の代わりに、裏のコマンドで待ち直しても同じ（終わった 1 本の代わりに 1 本増える）。
        for _ in 0..3 {
            let notices = watched.play(
                [
                    work(false, 0),
                    work(true, 0),
                    wrote("まだ走っています"),
                    work(true, 1),
                    work(false, 1),
                ],
                cx,
            );
            assert_eq!(notices, []);
        }
        assert_eq!(
            watched.activity(cx),
            ThreadActivity::Idle,
            "未確認の印も付けない"
        );

        let notices = watched.play(
            [
                work(false, 0),
                work(true, 0),
                wrote("CI が通りました"),
                work(false, 0),
            ],
            cx,
        );
        assert_eq!(
            notices,
            [completed("CI が通りました")],
            "終わった時は知らせる"
        );
        watched.discard();
    }

    /// いくつか待っているうちの 1 つが終わった時も、続きを書き終えたら知らせる。
    #[gpui::test]
    fn each_finished_piece_of_work_is_announced(cx: &mut gpui::TestAppContext) {
        let (watched, cx) = Watched::new("pieces", cx);
        watched.reply_leaving(2, cx);
        for left in [1, 0] {
            let text = format!("残り {left}");
            let notices = watched.play(
                [
                    work(false, left),
                    work(true, left),
                    wrote(&text),
                    work(false, left),
                ],
                cx,
            );
            assert_eq!(notices, [completed(&text)]);
        }
        watched.discard();
    }

    /// トーストに出す所要時間は、自分から動いた分の長さ（最後に送った文からの時間ではない）。
    #[gpui::test]
    fn the_notice_tells_how_long_its_own_run_took(cx: &mut gpui::TestAppContext) {
        let (watched, cx) = Watched::new("elapsed", cx);
        watched.reply_leaving(1, cx);
        let summaries = Rc::new(RefCell::new(Vec::new()));
        let recorder = summaries.clone();
        cx.update(|_window, cx| {
            cx.subscribe(&watched.panel, move |_panel, event: &PanelEvent, _cx| {
                if let PanelEvent::TurnEnded {
                    summary,
                    unprompted,
                    ..
                } = event
                {
                    recorder
                        .borrow_mut()
                        .push((summary.to_string(), *unprompted));
                }
            })
            .detach();
        });
        watched.panel.update(cx, |panel, _| {
            let an_hour_ago =
                std::time::Instant::now().checked_sub(std::time::Duration::from_secs(60 * 60));
            assert!(an_hour_ago.is_some(), "1 時間前の時刻を作れる");
            panel.threads[0].turn_started_at = an_hour_ago;
        });
        watched.play([work(true, 0), wrote("終わりました"), work(false, 0)], cx);
        let just_now = i18n::t!("agent.done", "elapsed" => human_elapsed(0));
        assert_eq!(summaries.take(), [(just_now, true)]);
        watched.discard();
    }

    /// 終了の確認には 1 スレッドを 1 回だけ数える。走っている・人を待っている間は、裏に何が残っていても
    /// そちらで数え、終わったプロセスの控えは数えない（もう止まっている）。
    #[gpui::test]
    fn each_thread_counts_once_as_unfinished_work(cx: &mut gpui::TestAppContext) {
        let (watched, cx) = Watched::new("unfinished", cx);
        watched.panel.update(cx, |panel, cx| {
            assert_eq!(panel.unfinished_work(), [], "何もしていない");
            panel.debug_report_background_work(false, 2, cx);
            assert_eq!(
                panel.unfinished_work(),
                [UnfinishedWork::WaitingForBackground]
            );
            panel.debug_report_background_work(true, 2, cx);
            assert_eq!(panel.unfinished_work(), [UnfinishedWork::Running]);

            panel.on_event(0, AgentEvent::TurnStarted, cx);
            assert_eq!(panel.unfinished_work(), [UnfinishedWork::Running]);
            let _answers = panel.debug_request_permission("gh run view", cx);
            assert_eq!(panel.unfinished_work(), [UnfinishedWork::WaitingForPerson]);
            panel.respond_permission(0, 0, cx);
            panel.on_event(0, turn_ended(), cx);
            panel.debug_report_background_work(false, 2, cx);
            assert_eq!(
                panel.unfinished_work(),
                [UnfinishedWork::WaitingForBackground],
                "返事は終わった（見ていないので未確認）"
            );

            panel.on_event(0, AgentEvent::SessionLost, cx);
            assert_eq!(panel.unfinished_work(), [], "プロセスはもう無い");
        });
        watched.discard();
    }

    /// コンピュータを寝かせない訳になるのは、放っておいても終わる物だけ。繰り返す予約・上限を過ぎた待ち・
    /// 上限より先の予約・人の答えを数えると、誰も見ていないコンピュータが起き続ける。
    #[gpui::test]
    fn only_work_that_ends_keeps_the_computer_awake(cx: &mut gpui::TestAppContext) {
        let (watched, cx) = Watched::new("awake", cx);
        let need = |minutes_since_it_moved: i64,
                    work: BackgroundWork,
                    cx: &mut gpui::VisualTestContext| {
            watched.panel.update(cx, |panel, cx| {
                panel.debug_report_background_work(false, 0, cx);
                let thread = &mut panel.threads[0];
                thread.background = work;
                thread.last_active_at_ms = now_unix_ms() - minutes_since_it_moved * 60_000;
                panel.awake_need()
            })
        };
        let tasks = |tasks: usize| BackgroundWork {
            tasks,
            ..BackgroundWork::default()
        };
        let reserved = |minutes_from_now: i64, repeats: bool| BackgroundWork {
            wakeups: vec![Wakeup {
                id: None,
                at_ms: now_unix_ms() + minutes_from_now * 60_000,
                repeats,
            }],
            ..BackgroundWork::default()
        };
        let both = BackgroundWork {
            tasks: 1,
            ..reserved(30, true)
        };
        let going_on = BackgroundWork {
            running: true,
            ..BackgroundWork::default()
        };

        assert_eq!(need(0, tasks(0), cx), None, "何も残っていない");
        assert_eq!(need(0, tasks(1), cx), Some(AwakeNeed::Waiting));
        assert_eq!(need(119, tasks(1), cx), Some(AwakeNeed::Waiting));
        assert_eq!(need(121, tasks(1), cx), None, "2 時間、何も起きていない");
        assert_eq!(need(0, reserved(30, false), cx), Some(AwakeNeed::Waiting));
        assert_eq!(
            need(30, reserved(-1, false), cx),
            Some(AwakeNeed::Waiting),
            "時刻は来た。これから動き出す"
        );
        assert_eq!(need(30, reserved(-3, false), cx), None, "起きた後の控え");
        assert_eq!(need(0, reserved(180, false), cx), None, "3 時間後の予約");
        assert_eq!(need(0, reserved(30, true), cx), None, "繰り返す予約だけ");
        assert_eq!(need(0, both, cx), Some(AwakeNeed::Waiting));
        assert_eq!(need(121, going_on, cx), Some(AwakeNeed::Running));

        watched.panel.update(cx, |panel, cx| {
            panel.on_event(0, AgentEvent::TurnStarted, cx);
            assert_eq!(panel.awake_need(), Some(AwakeNeed::Running), "返事の途中");
            panel.debug_report_background_work(true, 1, cx);
            let _answers = panel.debug_request_permission("gh run view", cx);
            assert_eq!(panel.awake_need(), None, "人の答えを待っている");
            panel.respond_permission(0, 0, cx);
            panel.on_event(0, turn_ended(), cx);
            panel.debug_report_background_work(false, 1, cx);
            assert_eq!(panel.awake_need(), Some(AwakeNeed::Waiting));

            // 何本かあれば、いちばん強い訳を返す。
            panel
                .threads
                .push(Thread::empty("もう 1 本".to_string(), 0));
            panel.on_event(1, AgentEvent::TurnStarted, cx);
            assert_eq!(panel.awake_need(), Some(AwakeNeed::Running));
            panel.on_event(1, turn_ended(), cx);
            assert_eq!(panel.awake_need(), Some(AwakeNeed::Waiting));

            panel.on_event(0, AgentEvent::SessionLost, cx);
            assert_eq!(panel.awake_need(), None, "プロセスはもう無い");
        });
        watched.discard();
    }

    /// 自分から動いて何かを書き終えたのでなければ、知らせない。
    #[gpui::test]
    fn only_a_run_of_its_own_that_wrote_something_is_announced(cx: &mut gpui::TestAppContext) {
        let (watched, cx) = Watched::new("nothing", cx);
        assert_eq!(
            watched.play([work(true, 0), work(false, 0)], cx),
            [],
            "起動した時の走りは、何も書かない"
        );

        watched.reply_leaving(1, cx);
        assert_eq!(
            watched.play([work(false, 0)], cx),
            [],
            "終わった物があっても、続きを書くまでは知らせない"
        );
        assert_eq!(
            watched.play([work(true, 0), work(false, 0)], cx),
            [],
            "動いただけで何も書かなかった"
        );
        assert_eq!(
            watched.play([work(true, 0), wrote("終わりました"), work(false, 0)], cx),
            [completed("終わりました")],
            "続きを書いた時に知らせる（減ったのは、その前の走りの間でも）"
        );

        // 「走っていない」がターンの終わりより後に届いても、同じ返事を 2 回は知らせない。
        let notices = watched.play(
            [
                AgentEvent::TurnStarted,
                work(true, 0),
                wrote("答えです"),
                turn_ended(),
                work(false, 0),
            ],
            cx,
        );
        assert_eq!(notices, [completed("答えです")]);
        watched.discard();
    }

    /// 裏の作業の無いふつうの返事は、これまでどおり 1 回だけ知らせる。返事の間も「走っている」は届くが、
    /// 自分から動いた分ではない。
    #[gpui::test]
    fn an_ordinary_reply_is_announced_once(cx: &mut gpui::TestAppContext) {
        let (watched, cx) = Watched::new("ordinary", cx);
        watched.reply_leaving(0, cx);
        watched.discard();
    }

    /// 自分から動いている途中に文を送ったら、終わりの知らせはその返事の分だけ（2 つ出さない）。
    #[gpui::test]
    fn a_message_sent_in_the_middle_of_its_own_run_is_announced_once(
        cx: &mut gpui::TestAppContext,
    ) {
        let (watched, cx) = Watched::new("interleaved", cx);
        watched.reply_leaving(1, cx);
        let notices = watched.play(
            [
                work(false, 0),
                work(true, 0),
                wrote("CI が通りました。"),
                AgentEvent::TurnStarted,
                wrote("はい、続けます"),
                turn_ended(),
                work(false, 0),
            ],
            cx,
        );
        assert_eq!(notices.len(), 1, "{notices:?}");
        watched.discard();
    }

    /// 途中で承認を求めた走りは、まだ待っている物があっても終わりを知らせる。承認待ちの印（ステータスバー・
    /// Task の「止まっている」）を下ろすのはこの知らせだけなので、黙ると答えた後も残り続ける。
    #[gpui::test]
    fn a_run_that_asked_a_person_is_announced_even_while_it_still_waits(
        cx: &mut gpui::TestAppContext,
    ) {
        let (watched, cx) = Watched::new("asked", cx);
        watched.reply_leaving(1, cx);
        assert_eq!(watched.play([work(true, 1)], cx), []);
        watched.panel.update(cx, |panel, cx| {
            let answers = panel.debug_request_permission("gh run view", cx);
            panel.respond_permission(0, 0, cx);
            drop(answers);
        });
        let notices = watched.play([wrote("まだ走っています"), work(false, 1)], cx);
        assert_eq!(notices, [completed("まだ走っています")]);
        watched.discard();
    }
}
