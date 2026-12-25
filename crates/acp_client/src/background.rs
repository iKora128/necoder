//! background — **ターンの外で続いている仕事**（裏のコマンド・自分から動き直した走り・予約した起床）。
//!
//! Claude は返事を終えた後も働く。コマンドを裏で走らせて結果を待ち、終わった知らせで自分から動き直す。
//! 「25 分後に起こして」と自分で予約もする。どれも ACP の標準の更新には出ないので、necoder からは
//! 「返事が終わって静かになったスレッド」と見分けがつかない。2026-12-23 に、CI を裏で待っていた Claude を
//! 「使っていないエージェント」として止めてしまい、待っていた結果を受け取る者がいなくなった
//! （止める側の決まりは `agent_panel` の `idle.rs`）。
//!
//! 知る道は `claude-agent-acp` 固有のものが 2 つある（0.117.1 の実物で確認・
//! `examples/probe_background.rs`）:
//!
//! - **SDK のメッセージの中継**（[`watch`] が `_meta` で頼む）。`background_tasks_changed` は裏で動いて
//!   いる物の全量、`session_state_changed` はいま走っているかを運ぶ。
//! - **道具の結果**（`tool_call_update` の `_meta.claudeCode.toolResponse`）。予約した起床は上の全量に
//!   載らないので、`ScheduleWakeup` と `Cron*` の結果から時刻を読む。
//!
//! どちらも送ってこないエージェントでは空のまま＝ターンの終わりだけを見る扱いになる。

use agent_client_protocol::schema::v1;
use serde_json::Value;

/// ターンの外で続いている仕事の全量。エージェントのプロセスごとに空から数える。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BackgroundWork {
    /// いま走っている（ターンの間と、自分から動き直している間）。
    pub running: bool,
    /// 裏で動いている物（コマンド・見張り・サブエージェント）の数。
    pub tasks: usize,
    /// 予約した起床。起きたかどうかは届かないので、時刻を過ぎた物も残っている。
    pub wakeups: Vec<Wakeup>,
}

/// 予約した起床 1 つ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wakeup {
    /// `CronCreate` の予約の id。`ScheduleWakeup` の結果には id が無い（新しい予約が前の予約を
    /// 置き換えるので、持つのは 1 つだけ）。
    pub id: Option<String>,
    /// 起きる時刻（unix ms）。
    pub at_ms: i64,
    /// 繰り返す予約か。`at_ms` は次の 1 回で、起きた後に次の時刻は届かない。
    pub repeats: bool,
}

impl BackgroundWork {
    /// まだ終わっていない仕事があるか（エージェントを止めると失われる物があるか）。
    pub fn is_pending(&self, now_ms: i64) -> bool {
        self.running || self.waiting_count(now_ms) > 0
    }

    /// 待っている物の数（裏で動いている物と、これから来る起床）。時刻を過ぎた 1 回きりの予約は、もう
    /// 起きた物として数えない。
    pub fn waiting_count(&self, now_ms: i64) -> usize {
        let wakeups = self
            .wakeups
            .iter()
            .filter(|wakeup| wakeup.repeats || wakeup.at_ms > now_ms)
            .count();
        self.tasks + wakeups
    }

    /// 中継された SDK のメッセージを反映する（関係の無いメッセージは読み飛ばす）。
    pub(crate) fn apply_sdk_message(&mut self, message: &Value) {
        if text(message, "type") != Some("system") {
            return;
        }
        match text(message, "subtype") {
            // 差分ではなく毎回全量。`ambient` は作業ではない常駐の見張り（SDK が数えるなと言っている）。
            Some("background_tasks_changed") => {
                if let Some(tasks) = message.get("tasks").and_then(Value::as_array) {
                    self.tasks = tasks.iter().filter(|task| !flag(task, "ambient")).count();
                }
            }
            Some("session_state_changed") => {
                self.running =
                    matches!(text(message, "state"), Some("running" | "requires_action"));
            }
            _ => {}
        }
    }

    /// 道具の結果（`tool_call_update` の `_meta`）から予約を反映する（予約の道具でなければ読み飛ばす）。
    pub(crate) fn apply_tool_result(&mut self, meta: Option<&v1::Meta>) {
        let Some(claude_code) = meta.and_then(|meta| meta.get("claudeCode")) else {
            return;
        };
        let Some(response) = claude_code.get("toolResponse") else {
            return;
        };
        match text(claude_code, "toolName") {
            Some("ScheduleWakeup") if flag(response, "stopped") => self.forget_loop_wakeup(),
            Some("ScheduleWakeup") => {
                if let Some(at_ms) = time(response, "scheduledFor") {
                    self.forget_loop_wakeup();
                    self.wakeups.push(Wakeup {
                        id: None,
                        at_ms,
                        repeats: false,
                    });
                }
            }
            Some("CronCreate") => self.wakeups.extend(cron_job(response)),
            Some("CronDelete") => {
                if flag(response, "endedLoopWakeup") {
                    self.forget_loop_wakeup();
                }
                let deleted = text(response, "id");
                self.wakeups
                    .retain(|wakeup| wakeup.id.is_none() || wakeup.id.as_deref() != deleted);
            }
            // 全部の一覧。再開で戻ってきた予約は、これでしか分からない。
            Some("CronList") => {
                if let Some(jobs) = response.get("jobs").and_then(Value::as_array) {
                    self.wakeups.retain(|wakeup| wakeup.id.is_none());
                    self.wakeups.extend(jobs.iter().filter_map(cron_job));
                }
            }
            _ => {}
        }
    }

    fn forget_loop_wakeup(&mut self) {
        self.wakeups.retain(|wakeup| wakeup.id.is_some());
    }
}

/// `Cron*` の結果 1 件。次の時刻が無い予約は待ちようが無いので読まない。
fn cron_job(job: &Value) -> Option<Wakeup> {
    Some(Wakeup {
        id: Some(text(job, "id")?.to_string()),
        at_ms: time(job, "nextFireAt")?,
        repeats: flag(job, "recurring"),
    })
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// unix ms の時刻。予約の時刻は散らしてあり、小数で届くことがある（`1798038415721.6025`）。
fn time(value: &Value, key: &str) -> Option<i64> {
    value.get(key).and_then(Value::as_f64).map(|ms| ms as i64)
}

/// `session/new` / `session/load` の `_meta` に、裏の作業の知らせを中継する指定を足す
/// （`emitRawSDKMessages`・元からある指定は残す）。種類で絞るのは、全部だと本文が二重に流れるため。
pub(crate) fn watch(meta: Option<v1::Meta>) -> v1::Meta {
    let mut meta = meta.unwrap_or_default();
    let claude_code = meta
        .entry("claudeCode")
        .or_insert_with(|| serde_json::json!({}));
    if let Some(relayed) = claude_code.as_object_mut().and_then(|claude_code| {
        claude_code
            .entry("emitRawSDKMessages")
            .or_insert_with(|| serde_json::json!([]))
            .as_array_mut()
    }) {
        relayed.extend(
            ["background_tasks_changed", "session_state_changed"]
                .map(|subtype| serde_json::json!({ "type": "system", "subtype": subtype })),
        );
    }
    meta
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tool_result(name: &str, response: Value) -> v1::Meta {
        let mut meta = v1::Meta::new();
        meta.insert(
            "claudeCode".to_string(),
            json!({ "toolName": name, "toolResponse": response }),
        );
        meta
    }

    /// 裏で動いている物は毎回全量で届く。仕事ではない常駐の見張り（`ambient`）は数えない。
    #[test]
    fn background_tasks_replace_the_count_and_ambient_ones_do_not_count() {
        let mut work = BackgroundWork::default();
        work.apply_sdk_message(&json!({
            "type": "system", "subtype": "background_tasks_changed", "tasks": [
                { "task_id": "b1", "task_type": "local_bash", "description": "Wait for CI" },
                { "task_id": "b2", "task_type": "local_bash", "description": "Tests" },
                { "task_id": "w1", "task_type": "local_bash", "description": "watcher", "ambient": true },
            ],
        }));
        assert_eq!(work.tasks, 2);
        work.apply_sdk_message(&json!({
            "type": "system", "subtype": "background_tasks_changed", "tasks": [],
        }));
        assert_eq!(work, BackgroundWork::default());
    }

    #[test]
    fn the_session_state_says_whether_it_is_running() {
        let mut work = BackgroundWork::default();
        for (state, running) in [
            ("running", true),
            ("requires_action", true),
            ("idle", false),
        ] {
            work.apply_sdk_message(&json!({
                "type": "system", "subtype": "session_state_changed", "state": state,
            }));
            assert_eq!(work.running, running, "{state}");
        }
    }

    /// 中継される物のうち、裏の作業でないもの（コネクタを見張るセッションの `init` など）では何も変えない。
    #[test]
    fn other_sdk_messages_change_nothing() {
        let mut work = BackgroundWork {
            running: true,
            tasks: 1,
            ..Default::default()
        };
        let before = work.clone();
        for message in [
            json!({ "type": "system", "subtype": "init", "tasks": [], "state": "idle" }),
            json!({ "type": "command_lifecycle", "state": "completed" }),
            json!({ "type": "system", "subtype": "background_tasks_changed" }),
        ] {
            work.apply_sdk_message(&message);
            assert_eq!(work, before, "{message}");
        }
    }

    /// `ScheduleWakeup` は結果に起きる時刻を書く。次の予約は前の予約を置き換え、止めたら忘れる。
    #[test]
    fn a_scheduled_wakeup_is_read_from_the_tool_result() {
        let mut work = BackgroundWork::default();
        let scheduled = |at_ms: i64| {
            tool_result(
                "ScheduleWakeup",
                json!({ "scheduledFor": at_ms, "clampedDelaySeconds": 60, "wasClamped": false }),
            )
        };
        for at_ms in [1_798_042_000_000, 1_798_038_780_000] {
            work.apply_tool_result(Some(&scheduled(at_ms)));
        }
        assert_eq!(
            work.wakeups,
            vec![Wakeup {
                id: None,
                at_ms: 1_798_038_780_000,
                repeats: false
            }]
        );
        work.apply_tool_result(Some(&tool_result(
            "ScheduleWakeup",
            json!({ "scheduledFor": 0, "clampedDelaySeconds": 0, "wasClamped": false,
                    "stopped": true, "cancelledWakeups": 1 }),
        )));
        assert_eq!(work.wakeups, Vec::new());
    }

    /// `Cron*` の予約は id で足し引きする。一覧（`CronList`）は全量で、`ScheduleWakeup` の分には触らない。
    #[test]
    fn cron_jobs_are_added_removed_and_listed_by_id() {
        let mut work = BackgroundWork::default();
        work.apply_tool_result(Some(&tool_result(
            "ScheduleWakeup",
            json!({ "scheduledFor": 5_000 }),
        )));
        let ids = |work: &BackgroundWork| -> Vec<Option<String>> {
            work.wakeups
                .iter()
                .map(|wakeup| wakeup.id.clone())
                .collect()
        };
        for (id, at_ms, recurring) in [
            ("daily", 1_798_727_358_131.648, true),
            ("once", 9_000.0, false),
        ] {
            work.apply_tool_result(Some(&tool_result(
                "CronCreate",
                json!({ "id": id, "humanSchedule": "", "recurring": recurring, "nextFireAt": at_ms }),
            )));
        }
        assert_eq!(
            work.wakeups[1],
            Wakeup {
                id: Some("daily".to_string()),
                at_ms: 1_798_727_358_131,
                repeats: true
            }
        );
        work.apply_tool_result(Some(&tool_result("CronDelete", json!({ "id": "daily" }))));
        assert_eq!(ids(&work), vec![None, Some("once".to_string())]);
        work.apply_tool_result(Some(&tool_result(
            "CronList",
            json!({ "jobs": [{ "id": "restored", "recurring": true, "nextFireAt": 7_000 }] }),
        )));
        assert_eq!(ids(&work), vec![None, Some("restored".to_string())]);
    }

    /// 残っている仕事: 走っている・裏で動いている物がある・これから起きる予約がある。
    #[test]
    fn past_one_shot_wakeups_are_no_longer_pending() {
        let now = 1_000;
        let with_wakeup = |at_ms: i64, repeats: bool| BackgroundWork {
            wakeups: vec![Wakeup {
                id: None,
                at_ms,
                repeats,
            }],
            ..Default::default()
        };
        assert!(!BackgroundWork::default().is_pending(now));
        assert!(BackgroundWork {
            running: true,
            ..Default::default()
        }
        .is_pending(now));
        assert!(BackgroundWork {
            tasks: 1,
            ..Default::default()
        }
        .is_pending(now));
        assert!(with_wakeup(now + 1, false).is_pending(now));
        assert!(!with_wakeup(now, false).is_pending(now));
        assert!(with_wakeup(now, true).is_pending(now), "次の回がまだある");
    }

    /// 予約に関係の無い道具・途中経過・失敗の結果では何も変えない。
    #[test]
    fn other_tool_updates_change_nothing() {
        let mut work = BackgroundWork {
            wakeups: vec![Wakeup {
                id: None,
                at_ms: 5_000,
                repeats: false,
            }],
            ..Default::default()
        };
        let before = work.clone();
        let mut started = v1::Meta::new();
        started.insert(
            "claudeCode".to_string(),
            json!({ "toolName": "ScheduleWakeup" }),
        );
        for meta in [
            None,
            Some(tool_result("Bash", json!({ "stdout": "ok" }))),
            Some(tool_result("ScheduleWakeup", json!("error"))),
            Some(tool_result("CronList", json!("error"))),
            Some(started),
        ] {
            work.apply_tool_result(meta.as_ref());
            assert_eq!(work, before, "{meta:?}");
        }
    }

    /// プリセットの指定（道具・コネクタの見張り）に足すだけで、上書きしない。
    #[test]
    fn watching_keeps_what_the_preset_asked_for() {
        let preset = crate::preset::SessionPreset {
            tools: Some(vec!["Read".to_string()]),
            watch_connectors: true,
            ..Default::default()
        };
        let background = [
            json!({ "type": "system", "subtype": "background_tasks_changed" }),
            json!({ "type": "system", "subtype": "session_state_changed" }),
        ];
        assert_eq!(
            Value::Object(watch(preset.to_meta())),
            json!({ "claudeCode": {
                "options": { "tools": ["Read"] },
                "emitRawSDKMessages": [
                    { "type": "system", "subtype": "init" }, background[0], background[1],
                ],
            } })
        );
        assert_eq!(
            Value::Object(watch(None)),
            json!({ "claudeCode": { "emitRawSDKMessages": background } })
        );
    }
}
