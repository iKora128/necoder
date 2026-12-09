//! スリープの抑止と電源・蓋の判定（mac だけ・旧ホストと同じコマンドを使う）。
//!
//! - 抑止は `caffeinate -i -s -w <自分の pid>`（idle sleep とシステムスリープを止める。ディスプレイは止めない。
//!   `-w` はホストが SIGKILL された時に caffeinate が残って Mac を起こし続けるのを防ぐ保険）
//! - 電源は `pmset -g ps`（読めなければ「挿さっている」に倒す — 据え置き機で黙って効かなくなるのを避ける）
//! - 蓋は `ioreg -r -k AppleClamshellState`（蓋のある機種にだけある項目）。power assertion では**蓋を閉じる
//!   スリープは止まらない**ので、蓋のある機種だと申告するために使う
//!
//! Windows（`SetThreadExecutionState`）と Linux（`systemd-inhibit`）の抑止は未対応（旧ホストと同じ）。

use std::io::Read as _;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

/// 子プロセスを走らせ、`timeout` を過ぎたら止めて `TimedOut` を返す（Node.js の `execFile` の timeout）。
pub(crate) fn output_with_timeout(
    mut command: Command,
    timeout: Duration,
) -> std::io::Result<Output> {
    command.stdin(Stdio::null());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    // 出力を並行して読む（パイプが詰まって子が終われない、を避ける）。
    let stdout_reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(pipe) = stdout.as_mut() {
            pipe.take(1024 * 1024).read_to_end(&mut bytes)?;
        }
        Ok::<_, std::io::Error>(bytes)
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(pipe) = stderr.as_mut() {
            pipe.take(1024 * 1024).read_to_end(&mut bytes)?;
        }
        Ok::<_, std::io::Error>(bytes)
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill()?;
            child.wait()?;
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "子プロセスが時間内に終わりません",
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let joined = |reader: std::thread::JoinHandle<std::io::Result<Vec<u8>>>| {
        reader
            .join()
            .map_err(|_| std::io::Error::other("出力を読むスレッドが落ちた"))?
    };
    Ok(Output {
        status,
        stdout: joined(stdout_reader)?,
        stderr: joined(stderr_reader)?,
    })
}

/// 蓋のある mac か（`AppleClamshellState` は蓋のある機種にだけ存在する）。
pub(crate) fn has_lid() -> bool {
    has_lid_with(cfg!(target_os = "macos"), || {
        let mut command = child_process::command("/usr/sbin/ioreg");
        command.args(["-r", "-k", "AppleClamshellState"]);
        let output = output_with_timeout(command, Duration::from_secs(5))?;
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    })
}

/// [`has_lid`] の本体。蓋の概念が無い OS ではコマンドを呼ばない。読めなければ false（pair を落とさない）。
fn has_lid_with(macos: bool, run: impl FnOnce() -> std::io::Result<String>) -> bool {
    macos && run().is_ok_and(|output| output.contains("AppleClamshellState"))
}

/// 電源に挿さっているか。mac 以外と、読めない時は true（旧ホストと同じく「挿さっている」に倒す）。
pub(crate) fn on_ac_power() -> bool {
    if !cfg!(target_os = "macos") {
        return true;
    }
    let mut command = child_process::command("/usr/bin/pmset");
    command.args(["-g", "ps"]);
    match output_with_timeout(command, Duration::from_secs(5)) {
        Ok(output) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).contains("AC Power")
        }
        _ => true,
    }
}

/// `caffeinate` を起こしたもの（落とすと止まる）。
pub(crate) struct WakeLock {
    child: Child,
}

impl WakeLock {
    /// idle sleep とシステムスリープを止める（mac 専用）。
    pub(crate) fn hold() -> std::io::Result<WakeLock> {
        let child = child_process::command("/usr/bin/caffeinate")
            .args(["-i", "-s", "-w", &std::process::id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(WakeLock { child })
    }

    /// 試験用（スリープの抑止の試験は mac でだけ走る）。
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn id(&self) -> u32 {
        self.child.id()
    }
}

impl Drop for WakeLock {
    fn drop(&mut self) {
        if let Err(error) = self.child.kill() {
            eprintln!("Keep awake release: {error}");
        }
        if let Err(error) = self.child.wait() {
            eprintln!("Keep awake release: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// platform.test.mjs と同じ: 蓋のある mac だけを蓋スリープの対象と判定する。
    #[test]
    fn only_macs_with_a_lid_report_lid_sleep() {
        let with_lid = || Ok("  | \"AppleClamshellState\" = No\n".to_owned());
        assert!(has_lid_with(true, with_lid));
        assert!(!has_lid_with(true, || Ok(
            "  | \"IOPlatformUUID\" = \"x\"\n".to_owned()
        )));
        // 蓋の概念が無い OS では ioreg を呼ばない。
        assert!(!has_lid_with(false, || panic!("should not run")));
        // ioreg が無い/失敗する環境で pair を落とさない。
        assert!(!has_lid_with(true, || Err(std::io::Error::from(
            std::io::ErrorKind::NotFound
        ))));
    }

    #[cfg(unix)]
    #[test]
    fn stops_children_that_overrun_the_timeout() {
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 5"]);
        let started = Instant::now();
        let result = output_with_timeout(command, Duration::from_millis(200));
        assert_eq!(
            result.err().map(|error| error.kind()),
            Some(std::io::ErrorKind::TimedOut)
        );
        assert!(started.elapsed() < Duration::from_secs(3));
        let mut command = Command::new("sh");
        command.args(["-c", "printf necoder"]);
        let output = output_with_timeout(command, Duration::from_secs(5)).expect("output");
        assert_eq!(output.stdout, b"necoder");
    }
}
