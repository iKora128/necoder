//! Checks `session/fork` against a real agent, headless, through `acp_client::run_session_on`:
//! 1. Teach a codeword and keep the session id.
//! 2. Fork it and close without sending anything.
//! 3. Reopen the unused fork with `session/load` and ask for the codeword.
//! 4. Fork the source again and ask for the codeword.
//!
//! Also prints the cumulative cost each session reports.
//! Usage: `cargo run -p acp_client --example probe_fork -- "Claude Code" haiku` (billed; not run in CI).
use acp_client::{AgentEvent, SessionCommand, SessionPreferences};
use futures::StreamExt as _;
use std::sync::Arc;

const REMEMBER: &str =
    "Remember this codeword: PAPAYA. Do not use any tools. Reply with exactly: OK";
const RECALL: &str =
    "What was the codeword I asked you to remember? Do not use any tools. Reply with just the word.";

struct Outcome {
    session_id: String,
    resumed: bool,
    answer: String,
    /// Cumulative cost reports (USD).
    costs: Vec<f64>,
}

fn run(
    label: &str,
    preferences: SessionPreferences,
    prompt: Option<&str>,
    scratch: &std::path::Path,
) -> Outcome {
    let host = host::LocalHost::shared();
    let kind = acp_client::AgentKind::by_label(label).expect("未知のエージェント");
    let command = kind
        .resolve_command_on(
            host.as_ref(),
            scratch.to_path_buf(),
            None,
            acp_client::registry::load_cached().as_ref(),
        )
        .expect("解決に失敗")
        .expect("エージェントが導入されていない");
    let (command_tx, command_rx) = futures::channel::mpsc::unbounded();
    let (event_tx, mut event_rx) = futures::channel::mpsc::unbounded();
    let session = std::thread::spawn(move || {
        if let Err(error) = futures::executor::block_on(acp_client::run_session_on(
            Arc::clone(&host),
            command,
            preferences,
            command_rx,
            event_tx,
        )) {
            eprintln!("セッションが終わった: {error:#}");
        }
    });
    if let Some(prompt) = prompt {
        command_tx
            .unbounded_send(SessionCommand::Prompt(prompt.to_string()))
            .expect("送信路");
    }
    let mut started = None;
    let mut answer = String::new();
    let mut costs = Vec::new();
    futures::executor::block_on(async {
        while let Some(event) = event_rx.next().await {
            match event {
                AgentEvent::SessionStarted {
                    session_id,
                    resumed,
                    ..
                } => {
                    started = Some((session_id, resumed));
                    if prompt.is_none() {
                        break;
                    }
                }
                AgentEvent::AgentChunk(text) => answer.push_str(&text),
                AgentEvent::SessionCost { amount, .. } => costs.push(amount),
                AgentEvent::TurnEnded { .. } => break,
                AgentEvent::Failed(error) => {
                    eprintln!("[failed] {error}");
                    break;
                }
                _ => {}
            }
        }
    });
    drop(command_tx);
    session.join().ok();
    let (session_id, resumed) = started.expect("セッションが開かなかった");
    Outcome {
        session_id,
        resumed,
        answer: answer.trim().to_string(),
        costs,
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let label = args.next().unwrap_or_else(|| "Claude Code".to_string());
    let model = args.next();
    let scratch = std::env::temp_dir().join(format!("necoder-fork-probe-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).expect("使い捨てのフォルダを作れない");
    let preferences = || SessionPreferences {
        model: model.clone(),
        ..SessionPreferences::default()
    };

    let source = run(&label, preferences(), Some(REMEMBER), &scratch);
    println!(
        "[1 source] {} answer={:?} costs={:?}",
        source.session_id, source.answer, source.costs
    );

    let idle_fork = run(
        &label,
        SessionPreferences {
            fork: Some(source.session_id.clone()),
            ..preferences()
        },
        None,
        &scratch,
    );
    println!(
        "[2 fork, no prompt] {} resumed={}",
        idle_fork.session_id, idle_fork.resumed
    );

    let reloaded = run(
        &label,
        SessionPreferences {
            resume: Some(idle_fork.session_id.clone()),
            ..preferences()
        },
        Some(RECALL),
        &scratch,
    );
    println!(
        "[3 load the unused fork] {} resumed={} answer={:?} costs={:?}",
        reloaded.session_id, reloaded.resumed, reloaded.answer, reloaded.costs
    );

    let fork = run(
        &label,
        SessionPreferences {
            fork: Some(source.session_id.clone()),
            ..preferences()
        },
        Some(RECALL),
        &scratch,
    );
    println!(
        "[4 fork and ask] {} resumed={} answer={:?} costs={:?}",
        fork.session_id, fork.resumed, fork.answer, fork.costs
    );

    let remembers = |outcome: &Outcome| outcome.answer.to_uppercase().contains("PAPAYA");
    let checks = [
        (
            "fork は別の id で開く",
            idle_fork.session_id != source.session_id && idle_fork.resumed,
        ),
        (
            "送らずに閉じた fork を開き直せる",
            reloaded.resumed && remembers(&reloaded),
        ),
        (
            "fork した会話が合言葉を覚えている",
            fork.session_id != source.session_id && fork.resumed && remembers(&fork),
        ),
    ];
    for (name, ok) in &checks {
        println!("{} {name}", if *ok { "OK" } else { "NG" });
    }
    std::fs::remove_dir_all(&scratch).ok();
    if checks.iter().any(|(_, ok)| !ok) {
        std::process::exit(1);
    }
}
