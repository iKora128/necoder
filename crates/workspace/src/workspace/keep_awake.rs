//! エージェントが作業している間はコンピュータを寝かせない（O13・B17 Keep computer awake）。
//!
//! 放っておいた時のスリープ（idle sleep）が来ると、作業中のエージェントもその場で止まり、API への
//! 接続が切れてターンが途切れる。夜通し並べて走らせる使い方ではこれが一番の事故なので、設定
//! `keep_awake`（既定 `"working"`）の間は、**寝かせない訳（[`AwakeNeed`]）のあるスレッドが全窓で 1 本でも
//! ある間だけ** OS の「寝かせない」を掴み、0 本になったら放す。数えるのは全プロジェクトと Chat。
//!
//! | スレッド | 電源につないでいる | 電池 |
//! |---|---|---|
//! | 走っている（返事と、返事の後に自分から動いている分） | 寝かせない | 寝かせない |
//! | 裏のコマンドの結果か 1 回きりの予約を待っている（最後に動いてから 2 時間まで） | 寝かせない | 寝る |
//! | 承認・質問の答えを待っている、繰り返す予約だけが残っている | 寝る | 寝る |
//!
//! - 止めるのは放っておいた時のスリープだけ。画面は普通に消える。自分で選んだスリープ
//!   （メニューの「スリープ」）と、ノートの蓋を閉じた時のスリープは止めない（止められない）。
//! - 電池の時も走っている間は掴む。終われば放すので、掴む長さはターンの長さで頭打ちになる（スマホ連携の
//!   ホストが電池の間は掴まないのは、あちらが**終わりの無い**掴み方だから・JOURNAL 2026-09-13）。待つだけの
//!   間は、起動したままの開発サーバーでも 2 時間続くので、電池では掴まない（ユーザー判断 2026-12-25）。
//! - **訳が無くなっても、[`RELEASE_AFTER`] の間は放さない**。寝るまでの時間をとっくに過ぎている Mac は、
//!   放した瞬間に寝る（XNU の `IOPMrootDomain::getTimeToIdleSleep` が 0 を返す）。裏のコマンドが終わった知らせと
//!   続きを始めた知らせは別々に届くので、すぐ放すと、待っていた物が終わったその時に寝てしまう。
//! - macOS は `caffeinate -i -w <necoder の pid>`（necoder が落ちても一緒に抜ける）。Windows は
//!   `SetThreadExecutionState`（前景スレッドに付く・プロセスが終われば消える）。Linux は
//!   `systemd-inhibit --what=idle`（necoder が落ちても一緒に抜ける・2026-12-02）。ほかの OS は
//!   何もしない（設定の行も出さない）。
//!
//! 数え直すのはスレッドの状態台帳（`RunningRegistry`）と設定が変わるたび（Dock バッジと同じ経路）。待つ上限と
//! 電源の抜き差しは知らせが来ないので、訳がある間は [`RECHECK_EVERY`] おきにも見直す（訳が無ければ時計は
//! 持たない）。

use crate::workspace::*;
use agent_panel::{AwakeNeed, RunningRegistry};
use settings_core::KeepAwake;
use std::time::{Duration, Instant};

/// この OS で寝かせない手段を持っているか（持たない OS では何もしない）。
pub(crate) const KEEP_AWAKE_SUPPORTED: bool =
    cfg!(any(target_os = "macos", windows, target_os = "linux"));

/// 寝かせない訳がある間に見直す間隔。
const RECHECK_EVERY: Duration = Duration::from_secs(60);

/// 寝かせない訳が無くなってから、放すまでの間。
const RELEASE_AFTER: Duration = Duration::from_secs(60);

/// 「寝かせない」をどうするか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wish {
    /// 掴む（掴んでいれば持ち続ける）。
    Hold,
    /// 訳が無くなった。続きが始まるかもしれないので、少し待ってから放す。
    ReleaseSoon,
    /// すぐ放す。
    Release,
}

fn wish(mode: KeepAwake, need: Option<AwakeNeed>, on_battery: impl FnOnce() -> bool) -> Wish {
    match (mode, need) {
        (KeepAwake::Off, _) => Wish::Release,
        (KeepAwake::WhileWorking, Some(AwakeNeed::Running)) => Wish::Hold,
        (KeepAwake::WhileWorking, Some(AwakeNeed::Waiting)) if on_battery() => Wish::Release,
        (KeepAwake::WhileWorking, Some(AwakeNeed::Waiting)) => Wish::Hold,
        (KeepAwake::WhileWorking, None) => Wish::ReleaseSoon,
    }
}

/// 全窓のスレッドが寝かせないでほしい訳のうち、いちばん強い物。
fn strongest_need(cx: &App) -> Option<AwakeNeed> {
    quit_guard::workspace_windows(cx)
        .into_iter()
        .filter_map(|window| window.read(cx).ok())
        .flat_map(Workspace::every_session)
        .flat_map(|session| &session.fleet_agents)
        .filter_map(|panel| panel.read(cx).awake_need())
        .max()
}

/// OS の「寝かせない」の握り。落とす（drop）と放す。
trait WakeLock {
    /// まだ効いているか（外から殺された子プロセスなら false）。
    fn is_held(&mut self) -> bool;
}

/// OS に頼る 2 つ。テストでは偽物に替える。
struct Computer {
    hold_awake: Box<dyn Fn() -> anyhow::Result<Box<dyn WakeLock>>>,
    on_battery: Box<dyn Fn() -> bool>,
}

impl Default for Computer {
    fn default() -> Self {
        Self {
            hold_awake: Box::new(acquire_wake_lock),
            on_battery: Box::new(power_source::on_battery),
        }
    }
}

/// いま掴んでいる「寝かせない」。
#[derive(Default)]
struct KeepAwakeState {
    computer: Computer,
    lock: Option<Box<dyn WakeLock>>,
    /// 掴もうとして失敗した。訳がある間は掴み直さない（見直すたびに同じ失敗をログへ積まない）。
    /// 訳が無くなったら忘れて、次の作業でまた試す。
    failed: bool,
    /// 掴んだまま、放すのを待ち始めた時刻。
    releasing_since: Option<Instant>,
    /// 次の見直し。予約は 1 つだけで、仕掛け直すと前の予約は消える。
    recheck: Option<gpui::Task<()>>,
}

impl gpui::Global for KeepAwakeState {}

impl KeepAwakeState {
    /// 望みに合わせて掴む / 放す。
    fn apply(&mut self, wish: Wish, now: Instant) {
        // 外から止められていた（`caffeinate` を手で殺した等）なら、掴んでいない扱いに戻す。
        if self.lock.as_mut().is_some_and(|lock| !lock.is_held()) {
            self.lock = None;
        }
        match wish {
            Wish::Hold => {
                self.releasing_since = None;
                if self.lock.is_some() || self.failed {
                    return;
                }
                match (self.computer.hold_awake)() {
                    Ok(lock) => self.lock = Some(lock),
                    Err(error) => {
                        eprintln!("スリープを止められない（この作業の間は諦める）: {error:#}");
                        self.failed = true;
                    }
                }
            }
            Wish::ReleaseSoon => {
                let since = *self.releasing_since.get_or_insert(now);
                if self.lock.is_none() || now.duration_since(since) >= RELEASE_AFTER {
                    self.release();
                }
            }
            Wish::Release => self.release(),
        }
    }

    fn release(&mut self) {
        // drop で放す。
        self.lock = None;
        self.failed = false;
        self.releasing_since = None;
    }
}

/// 寝かせない訳・設定・電源を見直して、寝かせない / 放すを切り替える。
pub(crate) fn refresh_keep_awake(cx: &mut App) {
    if !KEEP_AWAKE_SUPPORTED {
        return;
    }
    // 設定は丸ごと複製せずに 1 項目だけ読む（台帳はターンの出来事のたびに変わる）。
    let mode = cx
        .try_global::<settings::SettingsGlobal>()
        .map(|global| global.settings().keep_awake_mode())
        .unwrap_or(KeepAwake::WhileWorking);
    let need = match mode {
        KeepAwake::WhileWorking => strongest_need(cx),
        KeepAwake::Off => None,
    };
    let now = cx.background_executor().now();
    let state = cx.default_global::<KeepAwakeState>();
    let wish = wish(mode, need, &state.computer.on_battery);
    state.apply(wish, now);
    let watching = need.is_some() || state.lock.is_some();
    let recheck = watching.then(|| {
        cx.spawn(async move |cx| {
            cx.background_executor().timer(RECHECK_EVERY).await;
            cx.update(refresh_keep_awake);
        })
    });
    cx.default_global::<KeepAwakeState>().recheck = recheck;
}

/// 起動時に 1 回だけ繋ぐ（main から呼ぶ）: スレッドの状態台帳と設定が変わるたびに見直す。
pub fn install_keep_awake(cx: &mut App) {
    cx.observe_global::<RunningRegistry>(refresh_keep_awake)
        .detach();
    cx.observe_global::<settings::SettingsGlobal>(refresh_keep_awake)
        .detach();
}

#[cfg(target_os = "macos")]
fn acquire_wake_lock() -> anyhow::Result<Box<dyn WakeLock>> {
    use anyhow::Context as _;
    use std::process::Stdio;

    /// 抱えている間だけ効く `caffeinate`。落とすと殺して回収する。
    struct Caffeinate(std::process::Child);

    impl WakeLock for Caffeinate {
        fn is_held(&mut self) -> bool {
            matches!(self.0.try_wait(), Ok(None))
        }
    }

    impl Drop for Caffeinate {
        fn drop(&mut self) {
            if let Err(error) = self.0.kill() {
                eprintln!("caffeinate を止められない: {error:#}");
            }
            // 回収しないとゾンビが残る（kill の直後なのですぐ返る）。
            if let Err(error) = self.0.wait() {
                eprintln!("caffeinate を回収できない: {error:#}");
            }
        }
    }

    // -i = 放っておいた時のスリープを止める（電池でも効く）。-w <pid> = necoder が落ちたら
    // caffeinate も抜ける（放し忘れて永久に起こし続けない保険）。画面（-d）は止めない。
    // -s（AC の時のシステムスリープ）も付けない: 人が選んだスリープまで止めたくない。
    let child = child_process::command("/usr/bin/caffeinate")
        .args(["-i", "-w", &std::process::id().to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("caffeinate を起動できない")?;
    Ok(Box::new(Caffeinate(child)))
}

#[cfg(windows)]
fn acquire_wake_lock() -> anyhow::Result<Box<dyn WakeLock>> {
    use windows_sys::Win32::System::Power::{
        SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
    };

    /// 前景スレッドに付けた「システムを起こしておく」実行状態。落とすと元に戻す。
    struct ThreadExecutionState;

    impl WakeLock for ThreadExecutionState {
        fn is_held(&mut self) -> bool {
            true
        }
    }

    impl Drop for ThreadExecutionState {
        fn drop(&mut self) {
            // SAFETY: 引数はフラグだけ。付けた時と同じ前景スレッドから呼ぶ（GPUI の observer は
            // 前景で走る）。ES_CONTINUOUS だけ = 付けていた要求を外す。
            let previous = unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
            if previous == 0 {
                eprintln!("スリープの抑止を解けない（SetThreadExecutionState）");
            }
        }
    }

    // SAFETY: 同上。ES_CONTINUOUS = 外すまで効き続ける。ES_SYSTEM_REQUIRED = 放っておいた時の
    // スリープを止める。画面（ES_DISPLAY_REQUIRED）は付けない＝画面は普通に消える。
    let previous = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
    if previous == 0 {
        anyhow::bail!("SetThreadExecutionState が失敗した");
    }
    Ok(Box::new(ThreadExecutionState))
}

/// Linux: systemd-logind の抑止（`systemd-inhibit`）。抱えている間だけ効き、落とすと止める。
///
/// `--what=idle` = 放っておいた時の自動サスペンド（GNOME の「自動サスペンド」は idle で走る）を止める。
/// 人が選んだサスペンド・蓋を閉じた時は止めない（`sleep` / `handle-lid-switch` は抱えない＝mac の
/// `caffeinate -i` と同じ線引き）。差分: GNOME は idle を止めると画面の消灯も止まる（mac は画面が消える）。
///
/// 抱える間の中身は `tail --pid=<necoder> -f /dev/null` ＝ necoder が落ちたら抜ける（caffeinate の `-w` と
/// 同じ保険）。systemd-inhibit と tail を同じプロセスグループに置き、放す時はグループごと止める。
#[cfg(target_os = "linux")]
fn acquire_wake_lock() -> anyhow::Result<Box<dyn WakeLock>> {
    use anyhow::Context as _;
    use std::os::unix::process::CommandExt as _;
    use std::process::Stdio;

    struct Inhibit(std::process::Child);

    impl WakeLock for Inhibit {
        fn is_held(&mut self) -> bool {
            matches!(self.0.try_wait(), Ok(None))
        }
    }

    impl Drop for Inhibit {
        fn drop(&mut self) {
            if let Ok(group) = libc::pid_t::try_from(self.0.id()) {
                // SAFETY: 自分で作ったプロセスグループ（先頭 = systemd-inhibit）へのシグナルだけ。
                if unsafe { libc::kill(-group, libc::SIGTERM) } != 0 {
                    eprintln!(
                        "systemd-inhibit を止められない: {:#}",
                        std::io::Error::last_os_error()
                    );
                }
            }
            if let Err(error) = self.0.wait() {
                eprintln!("systemd-inhibit を回収できない: {error:#}");
            }
        }
    }

    let child = child_process::command("systemd-inhibit")
        .args([
            "--what=idle",
            "--who=necoder",
            "--why=AI agent is working",
            "--mode=block",
            "tail",
            &format!("--pid={}", std::process::id()),
            "-f",
            "/dev/null",
        ])
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("systemd-inhibit を起動できない")?;
    Ok(Box::new(Inhibit(child)))
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
fn acquire_wake_lock() -> anyhow::Result<Box<dyn WakeLock>> {
    anyhow::bail!("この OS ではスリープを止める手段を持っていない")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    /// 掴んだ回数・放した回数を数える偽物のコンピュータ。
    #[derive(Default, Clone)]
    struct Counts {
        acquired: Rc<Cell<usize>>,
        released: Rc<Cell<usize>>,
        /// 掴んだ物を外から殺したら false。
        alive: Rc<Cell<bool>>,
        on_battery: Rc<Cell<bool>>,
    }

    struct FakeLock(Counts);

    impl WakeLock for FakeLock {
        fn is_held(&mut self) -> bool {
            self.0.alive.get()
        }
    }

    impl Drop for FakeLock {
        fn drop(&mut self) {
            self.0.released.set(self.0.released.get() + 1);
        }
    }

    impl Counts {
        /// このコンピュータに頼る、掴んでいない状態。
        fn state(&self) -> KeepAwakeState {
            let holding = self.clone();
            let on_battery = self.on_battery.clone();
            KeepAwakeState {
                computer: Computer {
                    hold_awake: Box::new(move || {
                        holding.acquired.set(holding.acquired.get() + 1);
                        holding.alive.set(true);
                        Ok(Box::new(FakeLock(holding.clone())) as Box<dyn WakeLock>)
                    }),
                    on_battery: Box::new(move || on_battery.get()),
                },
                ..KeepAwakeState::default()
            }
        }

        fn awake(&self) -> bool {
            self.acquired.get() > self.released.get()
        }
    }

    /// 走っている間はいつでも。待っているだけの間は、電源につないでいる時だけ。
    #[test]
    fn what_keeps_the_computer_awake() {
        let wish_of = |need, on_battery: bool| wish(KeepAwake::WhileWorking, need, || on_battery);
        for on_battery in [false, true] {
            assert_eq!(wish_of(Some(AwakeNeed::Running), on_battery), Wish::Hold);
            assert_eq!(wish_of(None, on_battery), Wish::ReleaseSoon);
        }
        assert_eq!(wish_of(Some(AwakeNeed::Waiting), false), Wish::Hold);
        assert_eq!(wish_of(Some(AwakeNeed::Waiting), true), Wish::Release);
        for need in [None, Some(AwakeNeed::Waiting), Some(AwakeNeed::Running)] {
            assert_eq!(
                wish(KeepAwake::Off, need, || false),
                Wish::Release,
                "off なら何があっても止めない"
            );
        }
    }

    #[test]
    fn the_lock_is_taken_once_and_released_a_while_after_work_stops() {
        let counts = Counts::default();
        let mut state = counts.state();
        let start = Instant::now();
        let second = |count: u64| start + Duration::from_secs(count);
        for at in [0, 1, 2] {
            state.apply(Wish::Hold, second(at));
        }
        assert_eq!(counts.acquired.get(), 1, "訳がある間は掴み直さない");
        assert_eq!(counts.released.get(), 0);

        state.apply(Wish::ReleaseSoon, second(10));
        state.apply(Wish::ReleaseSoon, second(69));
        assert_eq!(counts.released.get(), 0, "続きが始まるかもしれない");
        state.apply(Wish::Hold, second(69));
        state.apply(Wish::ReleaseSoon, second(80));
        state.apply(Wish::ReleaseSoon, second(139));
        assert_eq!(counts.released.get(), 0, "訳が無くなった時から数え直す");
        state.apply(Wish::ReleaseSoon, second(140));
        assert_eq!(counts.released.get(), 1);
        state.apply(Wish::ReleaseSoon, second(500));
        assert_eq!(counts.released.get(), 1, "放した後は何もしない");

        state.apply(Wish::Hold, second(600));
        assert_eq!(counts.acquired.get(), 2, "次の作業でまた掴む");
        state.apply(Wish::Release, second(600));
        assert_eq!(counts.released.get(), 2, "待たずに放す");
    }

    #[test]
    fn a_lock_killed_from_outside_is_taken_again() {
        let counts = Counts::default();
        let mut state = counts.state();
        state.apply(Wish::Hold, Instant::now());
        counts.alive.set(false);
        state.apply(Wish::Hold, Instant::now());
        assert_eq!(counts.acquired.get(), 2, "外から止められていたら掴み直す");
        assert_eq!(counts.released.get(), 1, "死んだ握りは片付ける");
    }

    #[test]
    fn a_failure_is_not_retried_until_the_next_piece_of_work() {
        let attempts = Rc::new(Cell::new(0));
        let counted = attempts.clone();
        let mut state = Counts::default().state();
        state.computer.hold_awake = Box::new(move || {
            counted.set(counted.get() + 1);
            Err(anyhow::anyhow!("caffeinate が無い"))
        });
        let now = Instant::now();
        state.apply(Wish::Hold, now);
        state.apply(Wish::Hold, now);
        assert_eq!(attempts.get(), 1, "同じ作業中の間は同じ失敗を繰り返さない");
        state.apply(Wish::ReleaseSoon, now);
        assert_eq!(attempts.get(), 1, "放す時は掴まない");
        state.apply(Wish::Hold, now);
        assert_eq!(attempts.get(), 2, "作業が一度終わったらまた試す");
    }

    /// 偽物のコンピュータで開いた窓 1 枚。
    struct Desk {
        workspace: Entity<Workspace>,
        counts: Counts,
        folder: PathBuf,
    }

    impl Desk {
        fn new<'a>(
            name: &str,
            cx: &'a mut gpui::TestAppContext,
        ) -> (Self, &'a mut gpui::VisualTestContext) {
            let folder = std::env::temp_dir()
                .join(format!("necoder_keep_awake_{name}_{}", std::process::id()));
            let project = folder.join("project");
            std::fs::create_dir_all(&project).expect("テスト用のフォルダを作れる");
            let counts = Counts::default();
            cx.update(|cx| {
                cx.set_global(counts.state());
                install_keep_awake(cx);
            });
            use_settings(&folder, "working", cx);
            let (workspace, cx) = cx.add_window_view(|_window, cx| {
                Workspace::new(vec![project], Theme::dark(), None, cx)
            });
            cx.run_until_parked();
            (
                Self {
                    workspace,
                    counts,
                    folder,
                },
                cx,
            )
        }

        fn agent(&self, cx: &mut gpui::VisualTestContext) -> Entity<AgentPanel> {
            self.workspace.read_with(cx, |workspace, _| {
                workspace.project_sessions.sessions[0].agent_panel.clone()
            })
        }

        /// 送信を待たずに届く知らせ: いま自分から動いているか・裏で動いている物の数。
        fn reports(&self, running: bool, tasks: usize, cx: &mut gpui::VisualTestContext) {
            self.agent(cx).update(cx, |panel, cx| {
                panel.debug_report_background_work(running, tasks, cx)
            });
            cx.run_until_parked();
        }

        fn awake(&self) -> bool {
            self.counts.awake()
        }

        fn discard(self) {
            if let Err(error) = std::fs::remove_dir_all(&self.folder) {
                eprintln!("テスト用のフォルダを消せない: {error}");
            }
        }
    }

    fn use_settings(folder: &std::path::Path, keep_awake: &str, cx: &mut gpui::TestAppContext) {
        let path = folder.join(format!("settings-{keep_awake}.json"));
        std::fs::write(
            &path,
            format!(r#"{{"onboarded":true,"agent_prewarm":false,"keep_awake":"{keep_awake}"}}"#),
        )
        .expect("テスト用の設定を書ける");
        cx.update(|cx| settings::init(Some(path), None, cx));
        cx.run_until_parked();
    }

    /// 何の知らせも届かないまま、時間だけが過ぎる。
    fn time_passes(duration: Duration, cx: &mut gpui::VisualTestContext) {
        cx.executor().advance_clock(duration);
        cx.run_until_parked();
    }

    /// 返事を終えた後も、裏のコマンドの結果を待っている間は寝かせない。寝ると、待っている物も、その続きも
    /// 止まる。以前は返事が終わった時に放していた。
    #[gpui::test]
    fn an_agent_waiting_for_background_work_keeps_the_computer_awake(
        cx: &mut gpui::TestAppContext,
    ) {
        let (desk, cx) = Desk::new("waiting", cx);
        assert!(!desk.awake(), "何もしていない");
        desk.reports(false, 1, cx);
        assert!(desk.awake(), "裏のコマンドの結果を待っている");
        time_passes(RECHECK_EVERY * 10, cx);
        assert!(desk.awake(), "10 分たっても、まだ待っている");
        desk.discard();
    }

    /// 待っていた物が終わって、送信を待たずに続きを書いている間も同じ（画面の状態は「待機中」のまま）。
    #[gpui::test]
    fn an_agent_going_on_by_itself_keeps_the_computer_awake(cx: &mut gpui::TestAppContext) {
        let (desk, cx) = Desk::new("own-run", cx);
        desk.reports(true, 0, cx);
        assert!(desk.awake());
        desk.discard();
    }

    /// 裏の作業が終わった知らせと、続きを始めた知らせは別々に届く。その間で放すと、長く放っておいた
    /// コンピュータは、待っていた物が終わったその時に寝る。
    #[gpui::test]
    fn it_is_not_let_go_between_a_finished_command_and_what_follows(cx: &mut gpui::TestAppContext) {
        let (desk, cx) = Desk::new("gap", cx);
        desk.reports(false, 1, cx);
        desk.reports(false, 0, cx);
        assert!(
            desk.awake(),
            "終わったばかり。これから続きを書くかもしれない"
        );
        desk.reports(true, 0, cx);
        desk.reports(false, 0, cx);
        assert_eq!(desk.counts.acquired.get(), 1, "その間、一度も放していない");
        assert_eq!(desk.counts.released.get(), 0);
        time_passes(RELEASE_AFTER, cx);
        assert!(!desk.awake(), "何も始まらなければ放す");
        desk.discard();
    }

    /// 電池の時は、走っている間だけ。待つだけの間は寝てよい。抜き差しは知らせが来ないので、待っている間に
    /// 見直して気づく。
    #[gpui::test]
    fn on_battery_an_agent_that_only_waits_lets_it_sleep(cx: &mut gpui::TestAppContext) {
        let (desk, cx) = Desk::new("battery", cx);
        desk.counts.on_battery.set(true);
        desk.reports(false, 1, cx);
        assert!(!desk.awake(), "電池で待つだけ");
        desk.reports(true, 1, cx);
        assert!(desk.awake(), "自分から動いている間は、返事の途中と同じ");
        desk.reports(false, 1, cx);
        assert!(!desk.awake(), "また待つだけになった");

        desk.counts.on_battery.set(false);
        time_passes(RECHECK_EVERY, cx);
        assert!(desk.awake(), "電源につないだ");
        desk.counts.on_battery.set(true);
        time_passes(RECHECK_EVERY, cx);
        assert!(!desk.awake(), "電源を抜いた");
        desk.discard();
    }

    /// 人の答えを待つ間は、裏に何が残っていても起こし続けない。
    #[gpui::test]
    fn an_agent_waiting_for_a_person_lets_it_sleep(cx: &mut gpui::TestAppContext) {
        let (desk, cx) = Desk::new("person", cx);
        desk.reports(true, 1, cx);
        assert!(desk.awake());
        let _answers = desk.agent(cx).update(cx, |panel, cx| {
            panel.debug_request_permission("gh run view", cx)
        });
        cx.run_until_parked();
        time_passes(RELEASE_AFTER, cx);
        assert!(!desk.awake());
        desk.agent(cx)
            .update(cx, |panel, cx| panel.respond_permission(0, 0, cx));
        cx.run_until_parked();
        assert!(desk.awake(), "答えたので、また走り出した");
        desk.discard();
    }

    /// 送った文への返事の途中（スレッドは先頭が走っていることにする）。
    fn is_replying(panel: &Entity<AgentPanel>, cx: &mut gpui::VisualTestContext) {
        panel.update(cx, |panel, cx| panel.debug_set_activities(cx));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_reply_keeps_the_computer_awake(cx: &mut gpui::TestAppContext) {
        let (desk, cx) = Desk::new("reply", cx);
        let agent = desk.agent(cx);
        is_replying(&agent, cx);
        assert!(desk.awake());
        desk.discard();
    }

    /// Chat の返事も、途中で寝ると途切れる。以前は Chat だけ数えていなかった（台帳に行が無い）。
    #[gpui::test]
    fn a_chat_reply_keeps_the_computer_awake(cx: &mut gpui::TestAppContext) {
        let (desk, cx) = Desk::new("chat", cx);
        let chat = desk.workspace.update_in(cx, |workspace, window, cx| {
            workspace.set_chat_mode(true, window, cx);
            workspace.agent_panel.clone()
        });
        assert!(chat.read_with(cx, |panel, _| panel.is_chat()));
        assert!(!desk.awake());
        is_replying(&chat, cx);
        assert!(desk.awake());
        desk.discard();
    }

    /// 設定で切ったら、待たずに放す。
    #[gpui::test]
    fn turning_the_setting_off_lets_go_at_once(cx: &mut gpui::TestAppContext) {
        let (desk, cx) = Desk::new("off", cx);
        desk.reports(true, 1, cx);
        assert!(desk.awake());
        use_settings(&desk.folder, "off", cx);
        assert!(!desk.awake());
        desk.reports(true, 2, cx);
        assert!(!desk.awake(), "切ってある間は掴まない");
        use_settings(&desk.folder, "working", cx);
        assert!(desk.awake(), "戻せば、また掴む");
        desk.discard();
    }

    /// 窓を閉じるとエージェントも止まる。もう誰も待っていないので放す。
    #[gpui::test]
    fn closing_the_window_lets_go(cx: &mut gpui::TestAppContext) {
        let (desk, cx) = Desk::new("closed", cx);
        desk.reports(false, 1, cx);
        assert!(desk.awake());
        let Desk {
            workspace,
            counts,
            folder,
        } = desk;
        drop(workspace);
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
        time_passes(RELEASE_AFTER, cx);
        assert!(!counts.awake());
        std::fs::remove_dir_all(folder).expect("テスト用のフォルダを消せる");
    }
}
