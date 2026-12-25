//! probe_background — 返事を終えた後も続く作業（裏のコマンド・予約した起床）が、送信を待たずに
//! `AgentEvent::BackgroundWork` で届くかを、実物の Claude で確かめる（`acp_client::background`）。
//!
//! ```sh
//! cargo run -p acp_client --example probe_background -- <作業フォルダ> [モデル]
//! ```
//!
//! 裏で 20 秒の `sleep` を走らせ、60 秒後の起床を予約させてターンを終える。その後は何も送らずに
//! 200 秒見る（予約の時刻は分の頭に繰り上がる）。「裏 1 → 裏 0 → 自分から動く」と、予約した時刻に
//! 自分から動くことが見えればよい。

use acp_client::{AgentEvent, PermissionKind, SessionCommand, SessionPreferences};
use futures::StreamExt as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const WATCH: Duration = Duration::from_secs(200);

const PROMPT: &str = "Do these in order. 1) Run `sleep 20 && echo done` with the Bash tool and \
run_in_background set to true. 2) Call ScheduleWakeup with delaySeconds 60, noop false, reason \
\"probe\", prompt \"Reply with just: woke\" (load it with ToolSearch if needed). 3) Reply with just \
\"waiting\" and end your turn. When the command finishes, reply with just \"command finished\".";

fn main() {
    let mut args = std::env::args().skip(1);
    let folder = PathBuf::from(args.next().expect("作業フォルダ"));
    let model = args.next().unwrap_or_else(|| "haiku".to_string());
    let host = host::LocalHost::shared();
    let command = acp_client::AgentKind::by_label("Claude Code")
        .expect("Claude Code")
        .resolve_command_on(
            host.as_ref(),
            folder,
            None,
            acp_client::registry::load_cached().as_ref(),
        )
        .expect("解決に失敗")
        .expect("Claude が導入されていない");
    let preferences = SessionPreferences {
        model: Some(model),
        ..SessionPreferences::default()
    };
    let (command_tx, command_rx) = futures::channel::mpsc::unbounded();
    let (event_tx, mut event_rx) = futures::channel::mpsc::unbounded();
    let worker = std::thread::spawn(move || {
        if let Err(error) = futures::executor::block_on(acp_client::run_session_on(
            host,
            command,
            preferences,
            command_rx,
            event_tx,
        )) {
            eprintln!("セッションが終わった: {error:#}");
        }
    });
    command_tx
        .unbounded_send(SessionCommand::Prompt(PROMPT.to_string()))
        .expect("送信路");

    // 見る時間が過ぎたら送信路を閉じる＝セッションが終わり、下のループも抜ける。
    let closer = std::thread::spawn(move || {
        std::thread::sleep(WATCH);
        drop(command_tx);
    });
    let started = Instant::now();
    futures::executor::block_on(async {
        while let Some(event) = event_rx.next().await {
            let at = started.elapsed().as_secs_f32();
            match event {
                AgentEvent::TurnStarted => println!("[{at:5.1}s] ターン開始"),
                AgentEvent::TurnEnded { reason } => println!("[{at:5.1}s] ターン終了 {reason:?}"),
                AgentEvent::AgentChunk(text) => println!("[{at:5.1}s] 本文 {text:?}"),
                AgentEvent::BackgroundWork(work) => println!(
                    "[{at:5.1}s] 走行 {}・裏 {}・予約 {:?}",
                    work.running, work.tasks, work.wakeups
                ),
                AgentEvent::PermissionRequest {
                    title,
                    options,
                    respond,
                    ..
                } => {
                    println!("[{at:5.1}s] 許可 {title}");
                    if let Some(allow) = options
                        .iter()
                        .position(|option| option.kind == PermissionKind::Allow)
                    {
                        respond.unbounded_send(allow).ok();
                    }
                }
                AgentEvent::Failed(error) => println!("[{at:5.1}s] 失敗 {error}"),
                _ => {}
            }
        }
    });
    closer.join().ok();
    worker.join().ok();
}
